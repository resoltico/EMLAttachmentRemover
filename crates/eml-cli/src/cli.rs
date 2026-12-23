//! Process-local arguments, request transport, signals and checked channels only.
use crate::human::HumanSink;
use clap::{
    Parser, ValueEnum,
    error::{ContextKind, ContextValue, ErrorKind},
};
use eml_core::catalog::{self, InterfaceIo};
use eml_core::{InvalidRequest, OutputLocation, RunControl, RunMode, RunRequest, RunResult};
use eml_protocol::{JsonSink, MAX_REQUEST_BYTES, decode_request};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Format {
    Human,
    Json,
}
const WINDOWS_POWERSHELL_UTF8: &str = "\n\nFor Windows PowerShell 5.1, set UTF-8 output before piping or capturing text:\n  [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding";

fn help_epilogue() -> String {
    let mut help = "Examples:\n  emlattachmentremover -- message.eml\n  emlattachmentremover --check --output-dir copies -- mail-folder\n  emlattachmentremover --format json -- message.eml".to_owned();
    if cfg!(windows) {
        help.push_str(WINDOWS_POWERSHELL_UTF8);
    }
    help
}

#[derive(Debug, Parser)]
#[command(name=env!("CARGO_PKG_NAME"),bin_name=env!("CARGO_PKG_NAME"),version=eml_core::product::VERSION_WITH_REVISION.as_str(),about=eml_core::product::PURPOSE,color=clap::ColorChoice::Never,disable_help_subcommand=true,after_help=help_epilogue())]
struct Arguments {
    /// Save copies in an existing folder; mirror selected directory trees.
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with = "request")]
    output_directory: Option<PathBuf>,
    /// Check inputs and planned destinations without writing copies.
    #[arg(long, conflicts_with = "request")]
    check: bool,
    /// Choose readable results or JSON lines.
    #[arg(long, value_enum, default_value = "human")]
    format: Format,
    /// Stream bounded removal and kept-attachment details as separate JSON records.
    #[arg(long, requires = "format")]
    full_detail: bool,
    /// Read a JSON request from FILE, or from stdin with '-'.
    #[arg(long,value_name="FILE|-",conflicts_with_all=["paths","output_directory","check"])]
    request: Option<OsString>,
    /// EML files or folders to process. Use '--' before filenames starting with '-'.
    /// Select hidden entries directly: scans skip dot names and Windows Hidden entries.
    /// On Windows, select the containing folder for literal device names such as CON.eml.
    #[arg(value_name = "PATH", required_unless_present = "request", value_parser = clap::builder::OsStringValueParser::new())]
    paths: Vec<OsString>,
}
#[derive(Debug)]
enum InputError {
    Io(io::Error),
    TooLarge,
    Cancelled,
    Setup(io::Error),
    Disconnected,
}
fn bounded_read(mut reader: impl Read, control: &RunControl) -> Result<Vec<u8>, InputError> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        if control.is_stopped() {
            return Err(InputError::Cancelled);
        }
        let capacity = buffer.len().min(MAX_REQUEST_BYTES + 1 - bytes.len());
        let count = match reader.read(&mut buffer[..capacity]) {
            Ok(count) => count,
            Err(error) => match error.kind() {
                io::ErrorKind::Interrupted => continue,
                _ => return Err(InputError::Io(error)),
            },
        };
        if control.is_stopped() {
            return Err(InputError::Cancelled);
        }
        match count {
            0 => return Ok(bytes),
            count => bytes.extend_from_slice(&buffer[..count]),
        }
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(InputError::TooLarge);
        }
    }
}
fn request_bytes(location: OsString, control: &RunControl) -> Result<Vec<u8>, InputError> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker_control = control.clone();
    let handle = thread::Builder::new()
        .name("request-reader".into())
        .spawn(move || {
            // Open and stdin locking are here too: even an open/FIFO wait must not
            // block main's independent cancellation loop before any processing.
            let result = if location == OsStr::new("-") {
                let input = io::stdin();
                bounded_read(input.lock(), &worker_control)
            } else {
                match File::open(Path::new(&location)) {
                    Ok(file) => bounded_read(file, &worker_control),
                    Err(error) => Err(InputError::Io(error)),
                }
            };
            // Receiver disappearance is intentional on cancellation/process exit.
            // This transport worker never performs source/output business work.
            drop(sender.send(result));
        })
        .map_err(InputError::Setup)?;
    drop(handle); // Never join a request read which may be blocked in the OS.
    loop {
        if control.is_stopped() {
            return Err(InputError::Cancelled);
        }
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => {
                if control.is_stopped() {
                    return Err(InputError::Cancelled);
                }
                return result;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(InputError::Disconnected),
        }
    }
}
fn terminal(writer: &mut impl Write, text: &str) -> io::Result<()> {
    writer.write_all(text.as_bytes())?;
    writer.flush()
}
fn diagnostic(text: &str, code: u8, control: &RunControl) -> u8 {
    if control.is_stopped() {
        return 130;
    }
    let mut stderr = io::stderr().lock();
    match terminal(&mut stderr, &format!("{}\n", text.trim_end_matches('\n'))) {
        Ok(()) => {
            if control.is_stopped() {
                130
            } else {
                code
            }
        }
        Err(_) => {
            if control.is_stopped() {
                130
            } else {
                1
            }
        }
    }
}
// Escape untrusted parser context before Clap adds its own readable line breaks.
// Usage comes only from the fixed command definition, not from argv values.
fn argument_error_text(mut error: clap::Error) -> String {
    let contexts: Vec<_> = error
        .context()
        .filter_map(|(kind, value)| {
            if !matches!(
                kind,
                ContextKind::InvalidValue | ContextKind::InvalidSubcommand
            ) && !(error.kind() == ErrorKind::UnknownArgument
                && matches!(kind, ContextKind::InvalidArg | ContextKind::Suggested))
            {
                return None;
            }
            let escape = |text: &str| eml_core::display::DisplayText::new(text).to_string();
            let value = match value {
                ContextValue::String(text) => ContextValue::String(escape(text)),
                ContextValue::Strings(text) => {
                    ContextValue::Strings(text.iter().map(|v| escape(v)).collect())
                }
                ContextValue::StyledStrs(text) => ContextValue::StyledStrs(
                    text.iter().map(|v| escape(&v.to_string()).into()).collect(),
                ),
                _ => return None,
            };
            Some((kind, value))
        })
        .collect();
    for (kind, value) in contexts {
        error.insert(kind, value);
    }
    error.to_string()
}
fn invalid_request(error: InvalidRequest, control: &RunControl) -> u8 {
    let failure = error.into_failure();
    diagnostic(&failure.diagnostic(), 2, control)
}
fn install_termination_handler(control: &RunControl) -> Result<(), ctrlc::Error> {
    let handler_control = control.clone();
    let mut already_stopped = false;
    // ctrlc invokes this on its dedicated thread, not inside the native signal
    // handler. Count delivered callbacks; standard Unix signals can coalesce.
    ctrlc::set_handler(move || {
        if already_stopped {
            let _ = writeln!(
                io::stderr(),
                "Stopped immediately after a second termination request."
            );
            std::process::exit(130);
        }
        already_stopped = true;
        handler_control.request_stop();
    })
}
fn document_request(
    location: OsString,
    working: PathBuf,
    control: &RunControl,
) -> Result<RunRequest, u8> {
    let bytes = match request_bytes(location, control) {
        Ok(bytes) => bytes,
        Err(InputError::Cancelled) => return Err(130),
        Err(InputError::TooLarge) => {
            return Err(diagnostic(catalog::REQUEST_DOCUMENT_TOO_LARGE, 2, control));
        }
        Err(InputError::Io(error)) => {
            return Err(diagnostic(
                &catalog::interface_io_error(InterfaceIo::ReadRequest, &error),
                2,
                control,
            ));
        }
        Err(InputError::Setup(error)) => {
            return Err(diagnostic(
                &catalog::interface_io_error(InterfaceIo::StartRequest, &error),
                1,
                control,
            ));
        }
        Err(InputError::Disconnected) => {
            return Err(diagnostic(catalog::REQUEST_READER_ENDED, 1, control));
        }
    };
    if control.is_stopped() {
        return Err(130);
    }
    let value = match decode_request(&bytes, working) {
        Ok(value) => value,
        Err(error) => {
            return Err(diagnostic(&error.to_string(), 2, control));
        }
    };
    if control.is_stopped() {
        return Err(130);
    }
    Ok(value)
}
pub(super) fn entry() -> u8 {
    let control = RunControl::default();
    if install_termination_handler(&control).is_err() {
        return diagnostic(catalog::STOP_HANDLER_UNAVAILABLE, 1, &control);
    }
    let mut raw: Vec<_> = std::env::args_os().collect();
    if cfg!(windows) {
        if raw
            .iter()
            .skip(1)
            .any(|arg| arg.as_encoded_bytes().contains(&b'"'))
        {
            return diagnostic(
                "A path contains a quote. If you quoted a folder path, remove the last backslash before its closing quote.",
                2,
                &control,
            );
        }
        if raw.len() == 2 && raw[1] == "/?" {
            raw[1] = "--help".into();
        }
    }
    let arguments = match Arguments::try_parse_from(raw) {
        Ok(value) => value,
        Err(error) => {
            let display = matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            );
            let text = error.to_string();
            return if display {
                if control.is_stopped() {
                    return 130;
                }
                match terminal(&mut io::stdout().lock(), &text) {
                    Ok(()) => 0,
                    Err(_) => 1,
                }
            } else {
                diagnostic(&argument_error_text(error), 2, &control)
            };
        }
    };
    if control.is_stopped() {
        return 130;
    }
    if arguments.full_detail && !matches!(arguments.format, Format::Json) {
        return diagnostic("--full-detail requires --format json", 2, &control);
    }
    let working = match std::env::current_dir() {
        Ok(value) => value,
        Err(error) => {
            return diagnostic(
                &catalog::interface_io_error(InterfaceIo::WorkingFolder, &error),
                2,
                &control,
            );
        }
    };
    let explicit_paths = arguments.request.is_none();
    let request = if let Some(location) = arguments.request {
        match document_request(location, working, &control) {
            Ok(request) => request,
            Err(exit) => return exit,
        }
    } else {
        RunRequest {
            paths: arguments.paths.into_iter().map(PathBuf::from).collect(),
            working_directory: working,
            output: arguments
                .output_directory
                .map_or(OutputLocation::BesideSource, OutputLocation::Directory),
            mode: if arguments.check {
                RunMode::Check
            } else {
                RunMode::Create
            },
        }
    };
    if control.is_stopped() {
        return 130;
    }
    let result = match arguments.format {
        Format::Json => {
            let writer = io::stdout().lock();
            let mut sink = if arguments.full_detail {
                JsonSink::full_detail(writer)
            } else {
                JsonSink::new(writer)
            };
            process(&request, explicit_paths, &control, &mut sink)
        }
        Format::Human => process(
            &request,
            explicit_paths,
            &control,
            &mut HumanSink::new(io::stdout().lock()),
        ),
    };
    match result {
        Ok(outcome) => {
            if let Some(delivery) = outcome.delivery_failure() {
                let total = outcome.total();
                let done = total.saturating_sub(outcome.counts().not_processed());
                let message = catalog::delivery_stopped(done, total);
                let mut stderr = io::stderr().lock();
                let _ = writeln!(stderr, "{message}");
                let _ = writeln!(stderr, "{}", delivery.operation_failure().diagnostic());
                if let Some(effects) = catalog::delivery_effects(&outcome) {
                    let _ = writeln!(stderr, "{effects}");
                }
            }
            status(outcome.result())
        }
        Err(error) => invalid_request(error, &control),
    }
}

fn process(
    request: &RunRequest,
    explicit_paths: bool,
    control: &RunControl,
    sink: &mut impl eml_core::EventSink,
) -> Result<eml_core::RunOutcome, InvalidRequest> {
    eml_core::batch::Batch::execute_command_line(request.clone(), explicit_paths, control, sink)
}

pub(super) const fn status(result: RunResult) -> u8 {
    match result {
        RunResult::Success => 0,
        RunResult::Failure => 1,
        RunResult::Interrupted => 130,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn native_arguments_are_preserved_and_request_conflicts_are_presence_based() {
        let args =
            Arguments::try_parse_from(["tool", "--request", "-", "--format", "json"]).unwrap();
        assert!(matches!(args.format, Format::Json));
        assert_eq!(args.request, Some("-".into()));
        for args in [vec!["tool"], vec!["tool", "--check"]] {
            assert_eq!(
                Arguments::try_parse_from(args).unwrap_err().kind(),
                ErrorKind::MissingRequiredArgument
            );
        }
        #[cfg(unix)]
        let native = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(b"mail\xff.eml".to_vec())
        };
        #[cfg(windows)]
        let native = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0x61, 0xd800, 0x2e, 0x65, 0x6d, 0x6c])
        };
        let args = Arguments::try_parse_from([
            OsString::from("tool"),
            OsString::from("--"),
            native.clone(),
        ])
        .unwrap();
        assert_eq!(args.paths, [PathBuf::from(native)]);
    }
    #[test]
    fn request_limit_requires_eof_and_rejects_one_more_byte_with_bounded_reads() {
        struct Reader {
            bytes: usize,
            calls: usize,
            eof: bool,
        }
        impl Read for Reader {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                assert!(buffer.len() <= 65_536);
                self.calls += 1;
                assert!(
                    self.calls <= 129,
                    "EOF or the size limit must terminate the read"
                );
                let count = buffer.len().min(self.bytes);
                self.eof |= count == 0;
                buffer[..count].fill(b' ');
                self.bytes -= count;
                Ok(count)
            }
        }
        let mut exact = Reader {
            bytes: 8_388_608,
            calls: 0,
            eof: false,
        };
        let bytes = bounded_read(&mut exact, &RunControl::default()).unwrap();
        assert_eq!(bytes.len(), 8_388_608);
        assert!(
            exact.eof,
            "Exact limit still requires an actual EOF observation"
        );
        let mut oversized = Reader {
            bytes: 8_388_609 + 4096,
            calls: 0,
            eof: false,
        };
        assert!(matches!(
            bounded_read(&mut oversized, &RunControl::default()),
            Err(InputError::TooLarge)
        ));
        assert_eq!(oversized.bytes, 4096);
    }
    #[test]
    fn unknown_arguments_escape_embedded_line_breaks_before_formatting() {
        let mut error = clap::Error::new(clap::error::ErrorKind::UnknownArgument);
        error.insert(
            ContextKind::InvalidArg,
            ContextValue::String("first\nsecond".into()),
        );
        let rendered = argument_error_text(error);
        assert!(rendered.contains("first<U+000A>second"), "{rendered:?}");
        assert!(!rendered.contains("first\nsecond"));
    }
    #[test]
    fn request_native_read_error_and_delivered_stop_are_distinct_from_eof() {
        struct Failure(Option<io::Error>);
        impl Read for Failure {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(self.0.take().expect("Native error must terminate the read"))
            }
        }
        let Err(InputError::Io(error)) = bounded_read(
            Failure(Some(io::Error::from_raw_os_error(5))),
            &RunControl::default(),
        ) else {
            panic!("Native read error was hidden");
        };
        assert_eq!(error.raw_os_error(), Some(5));
        let control = RunControl::default();
        control.request_stop();
        assert!(matches!(
            bounded_read(Cursor::new(b"{}"), &control),
            Err(InputError::Cancelled)
        ));
    }
    #[test]
    fn short_reads_and_interrupted_retry_preserve_document_bytes() {
        struct Short {
            offset: usize,
            retried: bool,
        }
        impl Read for Short {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.retried {
                    self.retried = true;
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let input = b"{\"protocol\":2}";
                let count = 2.min(buffer.len()).min(input.len() - self.offset);
                buffer[..count].copy_from_slice(&input[self.offset..self.offset + count]);
                self.offset += count;
                Ok(count)
            }
        }
        assert_eq!(
            bounded_read(
                Short {
                    offset: 0,
                    retried: false
                },
                &RunControl::default()
            )
            .unwrap(),
            b"{\"protocol\":2}"
        );
    }
}
