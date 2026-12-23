//! Human rendering of core outcomes; never a GUI protocol.
use eml_core::{
    Event, EventSink,
    catalog::{
        HeadlineMode, Outcome, OutcomeFacts, Removals, Severity, classify, fields, format_bytes,
    },
};
use eml_protocol::{BoundedEventBuffer, MAX_LINE_BYTES};
use std::io::{self, Write};
const LABEL_WIDTH: usize = 24;
const HUMAN_PART_LIMIT: usize = 32;
const HUMAN_NAME_CHARACTERS: usize = 120;
const ITEM_HEADER_WRAP: usize = 240;
const PATH_COLUMN: usize = LABEL_WIDTH + 1;
pub(crate) struct HumanSink<W> {
    writer: W,
    failed: bool,
    checking: bool,
}
impl<W: Write> HumanSink<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self {
            writer,
            failed: false,
            checking: false,
        }
    }
    fn deliver(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn into_inner(self) -> W {
        self.writer
    }
}
impl<W: Write> EventSink for HumanSink<W> {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Human output stream already failed",
            ));
        }
        let result = (|| {
            if let Event::Summary(summary) = &event {
                for refusal in summary.folder_refusals() {
                    let mut buffer = BoundedEventBuffer::new(MAX_LINE_BYTES);
                    writeln!(&mut buffer, "{}", refusal.error.explanation())?;
                    write_error(&mut buffer, &refusal.error)?;
                    self.deliver(buffer.bytes())?;
                }
            }
            let mut buffer = BoundedEventBuffer::new(MAX_LINE_BYTES);
            write_human(&mut buffer, &event, self.checking)?;
            self.deliver(buffer.bytes())?;
            if let Event::Start(start) = event {
                self.checking = start.check;
            }
            Ok(())
        })();
        self.failed = result.is_err();
        result
    }
}
fn write_error(writer: &mut impl Write, error: &eml_core::OperationFailure) -> io::Result<()> {
    let [code, phase, detail] = [fields::CODE, fields::PHASE, fields::DETAIL];
    write!(
        writer,
        "{:PATH_COLUMN$}[{code}: {} · {phase}: {} · {detail}: {}",
        "",
        error.code(),
        error.phase(),
        error.detail()
    )?;
    if let Some(native) = error.native_diagnostic() {
        write!(writer, " ({native})")?;
    }
    writeln!(writer, "]")
}
fn write_cleanup(writer: &mut impl Write, cleanup: &eml_core::CleanupReceipt) -> io::Result<()> {
    write!(
        writer,
        "{:PATH_COLUMN$}[{}: {}",
        "",
        fields::CLEANUP,
        eml_core::catalog::cleanup_label(cleanup.state)
    )?;
    if let Some(code) = cleanup.native_code {
        write!(writer, " · {}: {code}", fields::NATIVE_CODE)?;
    }
    if let Some(name) = &cleanup.residual_name {
        write!(
            writer,
            " · {}: {}",
            fields::RESIDUAL_RESOURCE,
            eml_core::display::DisplayPath::new(std::path::Path::new(name))
        )?;
    }
    writeln!(writer, "]")
}
fn inventory_refusal(error: Option<&eml_core::OperationFailure>) -> bool {
    error.is_some_and(|failure| {
        matches!(
            failure.code(),
            eml_core::ErrorCode::OutputOverlap | eml_core::ErrorCode::InputLimitExceeded
        )
    })
}

fn write_human(writer: &mut impl Write, event: &Event<'_>, checking: bool) -> io::Result<()> {
    match event {
        Event::Start(value) => {
            let inventory = if inventory_refusal(value.run_error.as_ref()) {
                String::new()
            } else {
                format!(" — {}", value.inventory_label())
            };
            writeln!(
                writer,
                "{} {}{inventory}{}{}",
                env!("CARGO_PKG_NAME"),
                eml_core::product::VERSION_WITH_REVISION.as_str(),
                if value.check {
                    " · check only, nothing is written"
                } else {
                    ""
                },
                if value.collection_complete || value.run_error.is_some() {
                    String::new()
                } else {
                    format!(" · {}", eml_core::catalog::COLLECTION_INCOMPLETE_NOTICE)
                }
            )?;
            if let Some(summary) = eml_core::catalog::skipped_summary(value.skipped) {
                writeln!(writer, "{summary}")?;
            }
            Ok(())
        }
        Event::Item(value) => write_item(writer, value, checking),
        Event::Summary(value) => {
            if value.possible_copy_aliases() {
                writeln!(writer, "{}", eml_core::catalog::POSSIBLE_COPY_ALIAS_NOTICE)?;
            }
            if value.mirrors_into_source_tree() {
                writeln!(writer, "{}", eml_core::catalog::MIRRORED_SOURCE_NOTICE)?;
            }
            for residue in value.residue() {
                writeln!(writer, "{}", eml_core::catalog::residue_notice(residue))?;
                for file in &residue.paths {
                    let path = eml_core::display::DisplayPath::new(&file.path);
                    writeln!(writer, "    {path} · {}", format_bytes(file.bytes))?;
                }
            }
            if let Some(error) = value.additional_folder_loss() {
                write_error(writer, error)?;
            }
            let totals = value.totals();
            let headline = totals.run_headline(
                if value.interrupted() {
                    HeadlineMode::Stopped
                } else if checking {
                    HeadlineMode::Check {
                        total: Some(value.email_count()),
                    }
                } else {
                    HeadlineMode::Done {
                        incomplete_create: false,
                    }
                },
                value.run_error(),
            );
            let mut summary = headline.verdict;
            if !headline.parts.is_empty() && !inventory_refusal(value.run_error()) {
                summary += " · ";
                summary += &headline.parts.join(" · ");
            }
            if let Some(error) = value.run_error() {
                write_run_failure(writer, &summary, error, value.result())?;
            } else {
                writeln!(
                    writer,
                    "{}. Exit {}{}",
                    summary,
                    crate::cli::status(value.result()),
                    if value.interrupted() {
                        "; interrupted"
                    } else {
                        ""
                    }
                )?;
            }
            Ok(())
        }
    }
}
fn write_run_failure(
    writer: &mut impl Write,
    summary: &str,
    error: &eml_core::OperationFailure,
    result: eml_core::RunResult,
) -> io::Result<()> {
    writeln!(writer, "{summary}. {}", error.explanation())?;
    write_error(writer, error)?;
    if let Some(cleanup) = error.cleanup() {
        write_cleanup(writer, cleanup)?;
    }
    writeln!(writer, "Exit {}", crate::cli::status(result))
}
fn write_item(
    writer: &mut impl Write,
    value: &eml_core::ItemEvent<'_>,
    checking: bool,
) -> io::Result<()> {
    use eml_core::{
        ItemOutcome,
        catalog::{Locale, Message},
        display::DisplayText,
    };
    let count_only = matches!(
        value.result,
        ItemOutcome::Refused(_) | ItemOutcome::Failed(_)
    );
    let facts = OutcomeFacts::from(&value.result);
    let data = value.result.metadata();
    let outcome = Outcome::from(&value.result);
    let failure = value.result.failure().map(|item| item.error());
    let label = outcome.label_for(failure);
    let source = eml_core::display::DisplayPath::new(value.source.display).to_string();
    write_label(writer, label, &source)?;
    let conflict = failure.is_some_and(|error| {
        matches!(
            error.code(),
            eml_core::ErrorCode::DestinationExists
                | eml_core::ErrorCode::DestinationCollision
                | eml_core::ErrorCode::SourceDestinationAlias
        )
    });
    let detail = if let Some(data) = data {
        let source_size = format_bytes(data.source_bytes);
        let count = data.removal_count();
        if count == 0 {
            format!(" · {source_size}")
        } else {
            let removals = Removals { attachments: count }.counts();
            if count_only || outcome.severity() == Severity::Failure {
                format!(" · {removals} · {source_size}")
            } else {
                format!(
                    " · {removals} · {source_size} → {}",
                    format_bytes(data.copy_bytes)
                )
            }
        }
    } else if let ItemOutcome::NoChange(facts) = &value.result {
        format!(" · {}", format_bytes(facts.source_bytes))
    } else {
        String::new()
    };
    if (conflict
        || (outcome.severity() != Severity::Failure
            && data.is_some_and(|d| d.removal_count() != 0)))
        && let Some(path) = value.destination
    {
        let destination = eml_core::display::DisplayPath::new(path.display).to_string();
        let width = label.chars().count().max(LABEL_WIDTH)
            + source.chars().count()
            + destination.chars().count()
            + detail.chars().count()
            + 4;
        if width > ITEM_HEADER_WRAP {
            write!(writer, "\n{:PATH_COLUMN$}→ {destination}", "")?;
        } else {
            write!(writer, " → {destination}")?;
        }
    }
    writeln!(writer, "{detail}")?;
    if let Some(data) = data.filter(|_| !count_only) {
        for part in data.removed.iter().take(HUMAN_PART_LIMIT) {
            let name =
                eml_core::catalog::part_name(part).with_character_limit(HUMAN_NAME_CHARACTERS);
            write!(writer, "{:PATH_COLUMN$}{name}", "")?;
            if let Some(reason) = eml_core::catalog::removed_reason(part.reason) {
                write!(writer, " ({reason})")?;
            }
            writeln!(writer, " · {}", format_bytes(part.bytes))?;
        }
    }
    if let Some(data) = data.filter(|_| !count_only)
        && data.removal_count() > data.removed.len().min(HUMAN_PART_LIMIT)
    {
        writeln!(
            writer,
            "{:PATH_COLUMN$}{}",
            "",
            eml_core::catalog::omitted_removal_detail(
                data.removal_count() - data.removed.len().min(HUMAN_PART_LIMIT)
            )
        )?;
    }
    let meaning = classify(&facts);
    if let Some(data) = data.filter(|_| !count_only) {
        if matches!(
            value.result,
            ItemOutcome::Created(..) | ItemOutcome::Planned(_)
        ) {
            let message = Message::SizeChange {
                bytes: data.size_change_bytes(),
            };
            writeln!(
                writer,
                "{:PATH_COLUMN$}{}",
                "",
                message.render(Locale::English)
            )?;
        }
        if matches!(
            value.result,
            ItemOutcome::Created(..) | ItemOutcome::Verified(..) | ItemOutcome::Planned(_)
        ) && data.stripped_fields.iter().any(|field| {
            matches!(
                field.rsplit(':').next(),
                Some(
                    "dkim-signature"
                        | "domainkey-signature"
                        | "arc-seal"
                        | "arc-message-signature"
                        | "arc-authentication-results"
                )
            )
        }) {
            let message = if checking {
                Message::SignatureWillBeRemoved
            } else {
                Message::SignatureRemoved
            };
            writeln!(
                writer,
                "{:PATH_COLUMN$}{}",
                "",
                message.render(Locale::English)
            )?;
        }
    }
    if let Some(failure) = value.result.failure() {
        writeln!(
            writer,
            "{:PATH_COLUMN$}{}",
            "",
            if checking {
                failure.error().check_explanation()
            } else {
                failure.error().explanation()
            }
        )?;
        write_error(writer, failure.error())?;
        for consequence in meaning.consequences {
            writeln!(writer, "{:PATH_COLUMN$}{}", "", consequence.text())?;
        }
        write_item_cleanup(writer, &facts.cleanup, failure.error().cleanup())?;
    }
    if count_only {
        return Ok(());
    }
    if value.result.attachments_kept() {
        writeln!(
            writer,
            "{:PATH_COLUMN$}{}",
            "",
            Message::AttachmentsKept {
                protected: value
                    .result
                    .retention()
                    .map_or(0, |facts| facts.protected_attachments),
            }
            .render(Locale::English)
        )?;
    }
    for part in value.result.kept().iter().take(HUMAN_PART_LIMIT) {
        let name = part
            .filename
            .as_ref()
            .map_or_else(
                || DisplayText::new(&part.content_type),
                DisplayText::filename,
            )
            .with_character_limit(HUMAN_NAME_CHARACTERS);
        let message = Message::Kept {
            name,
            reason: part.reason,
        };
        writeln!(
            writer,
            "{:PATH_COLUMN$}{}",
            "",
            message.render(Locale::English)
        )?;
    }
    Ok(())
}
fn write_item_cleanup(
    writer: &mut impl Write,
    effect: &eml_core::CleanupReceipt,
    operation: Option<&eml_core::CleanupReceipt>,
) -> io::Result<()> {
    if let Some(cleanup) = Some(effect)
        .filter(|receipt| receipt.state != eml_core::CleanupState::NotNeeded)
        .or(operation)
    {
        write_cleanup(writer, cleanup)?;
    }
    Ok(())
}
#[cfg(test)]
#[path = "../../../tests/support/output_writer.rs"]
mod output_writer;

#[cfg(test)]
mod tests {
    use super::output_writer::{Writer, start};
    use super::*;
    use eml_core::catalog::BatchTotals;
    use eml_core::{OutputLocation, RunControl, RunMode, RunRequest, RunResult, run};
    use std::{
        fs,
        path::{Path, PathBuf},
    };
    fn expected_human_start() -> String {
        format!(
            "emlattachmentremover {} — 1 email · check only, nothing is written\n",
            eml_core::product::VERSION_WITH_REVISION.as_str()
        )
    }
    #[test]
    fn item_limit_refusal_states_the_threshold_once_before_exit() {
        let error = eml_core::OperationFailure::item_limit();
        let h = BatchTotals::from([], 32768)
            .run_headline(HeadlineMode::Check { total: Some(32768) }, Some(&error));
        assert!(h.parts.is_empty());
        let mut bytes = Vec::new();
        write_run_failure(&mut bytes, &h.verdict, &error, RunResult::Failure).unwrap();
        let output = String::from_utf8(bytes).unwrap();
        assert_eq!(output.matches("32,768").count(), 1);
        assert!(output.starts_with(
            "Selection too large. More than 32,768 emails. Process the folder in parts."
        ));
        assert!(output.contains("INPUT_LIMIT_EXCEEDED · Phase: collection"));
        assert_eq!(crate::cli::status(RunResult::Failure), 1);
        assert_eq!(output.lines().last(), Some("Exit 1"));
    }
    #[test]
    fn partial_write_and_flush_failures_permanently_stop_human_output() {
        for flush in [false, true] {
            let mut sink = HumanSink::new(Writer {
                remaining: (!flush).then_some(7),
                fail_flush: flush,
                ..Writer::default()
            });
            assert!(sink.emit(Event::Start(&start())).is_err());
            let expected = expected_human_start();
            assert_eq!(
                sink.writer.bytes,
                if flush {
                    expected.as_bytes()
                } else {
                    &expected.as_bytes()[..7]
                }
            );
            assert_eq!(sink.writer.flush_calls, usize::from(flush));

            let calls = (
                sink.writer.write_calls,
                sink.writer.flush_calls,
                sink.writer.bytes.len(),
            );
            assert!(sink.emit(Event::Start(&start())).is_err());
            assert_eq!(
                (
                    sink.writer.write_calls,
                    sink.writer.flush_calls,
                    sink.writer.bytes.len()
                ),
                calls
            );
        }
    }
    #[test]
    fn a_refusal_is_counted_in_the_headline_and_its_own_json_field() {
        let root = root();
        fs::write(
            root.path().join("a.eml"),
            b"Content-Type: multipart/mixed\r\n\r\nbroken",
        )
        .unwrap();
        let req = request(root.path(), RunMode::Check);
        let mut human = HumanSink::new(Vec::new());
        let outcome = run(&req, &RunControl::default(), &mut human).unwrap();
        assert_eq!(outcome.counts().refused(), 1);
        assert!(
            String::from_utf8(human.into_inner())
                .unwrap()
                .contains("1 email · 1 can’t be copied. Exit 1")
        );
        let mut json = eml_protocol::JsonSink::new(Vec::new());
        run(&req, &RunControl::default(), &mut json).unwrap();
        let records: Vec<serde_json::Value> = String::from_utf8(json.into_inner())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records[1]["outcome"], "refused");
        assert_eq!(records[1]["error"]["code"], "MALFORMED");
        assert_eq!(records[2]["counts"]["refused"], 1);
        assert_eq!(records[2]["counts"]["failed"], 0);
        assert_eq!(records[2]["counts"]["not_processed"], 0);
        root.close().unwrap();
    }
    #[test]
    fn stopped_human_run_uses_settled_core_headline() {
        struct StopAfterTwo<'a> {
            human: HumanSink<Vec<u8>>,
            control: &'a RunControl,
            seen: usize,
        }
        impl EventSink for StopAfterTwo<'_> {
            fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
                let item = matches!(event, Event::Item(_));
                self.human.emit(event)?;
                if item {
                    self.seen += 1;
                    if self.seen == 2 {
                        self.control.request_stop();
                    }
                }
                Ok(())
            }
        }
        let root = root();
        fs::write(
            root.path().join("a.eml"),
            include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
        )
        .unwrap();
        fs::write(root.path().join("b.eml"), b"Subject: Plain\r\n\r\nBody\r\n").unwrap();
        fs::write(root.path().join("c.eml"), b"").unwrap();
        let mut req = request(root.path(), RunMode::Create);
        req.paths.extend(["b.eml".into(), "c.eml".into()]);
        let control = RunControl::default();
        let mut sink = StopAfterTwo {
            human: HumanSink::new(Vec::new()),
            control: &control,
            seen: 0,
        };
        run(&req, &control, &mut sink).unwrap();
        let text = String::from_utf8(sink.human.into_inner()).unwrap();
        assert_eq!(
            text.lines().last().unwrap(),
            "Stopped · 1 copy saved · 1 with nothing to remove · 1 attachment · 1 not processed. Exit 130; interrupted"
        );
    }
    fn root() -> tempfile::TempDir {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/event-tests");
        fs::create_dir_all(&parent).unwrap();
        tempfile::tempdir_in(parent).unwrap()
    }
    fn request(root: &Path, mode: RunMode) -> RunRequest {
        RunRequest {
            paths: vec!["a.eml".into()],
            working_directory: fs::canonicalize(root).unwrap(),
            output: OutputLocation::BesideSource,
            mode,
        }
    }
    #[test]
    fn unavailable_save_folder_is_refused_before_preview_items() {
        let root = root();
        fs::write(root.path().join("a.eml"), b"Subject: Mail\r\n\r\nBody\r\n").unwrap();
        let mut req = request(root.path(), RunMode::Check);
        req.output = OutputLocation::Directory("missing".into());
        let mut sink = HumanSink::new(Vec::new());
        assert!(matches!(
            run(&req, &RunControl::default(), &mut sink),
            Err(eml_core::InvalidRequest::OutputDirectory { .. })
        ));
        assert!(sink.into_inner().is_empty());
    }
    #[test]
    fn human_output_escapes_unsafe_filename_units_and_reports_real_failure_effect() {
        let root = root();
        let input = b"Content-Type: text/plain\r\n\r\nbody\r\n";
        fs::write(root.path().join("a.eml"), input).unwrap();
        fs::write(root.path().join("a.attachments-removed.eml"), b"different").unwrap();
        let mut req = request(root.path(), RunMode::Create);
        req.paths.push(PathBuf::from("missing\u{2028}\u{1b}.eml"));
        let mut sink = HumanSink::new(Vec::new());
        let outcome = run(&req, &RunControl::default(), &mut sink).unwrap();
        assert_eq!(outcome.result(), RunResult::Failure);
        assert!(outcome.run_error().is_none());
        assert_eq!(outcome.counts().failed(), 1);
        assert_eq!(outcome.counts().no_change(), 1);
        let text = String::from_utf8(sink.into_inner()).unwrap();
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{2028}'));
        assert!(!text.contains("No new copy was"));
        assert!(text.contains("missing<U+2028><U+001B>.eml"), "{text:?}");
        assert!(!text.contains("Discovery stopped"), "{text:?}");
        assert!(
            text.contains("No copies saved · 1 with nothing to remove · 1 can’t be copied."),
            "{text:?}"
        );
        assert!(text.trim_end().ends_with("Exit 1"), "{text:?}");
        assert_eq!(
            fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
            b"different"
        );
        root.close().unwrap();
    }
}

fn write_label(writer: &mut impl Write, label: &str, source: &str) -> io::Result<()> {
    write!(writer, "{label:<LABEL_WIDTH$} {source}")
}
#[cfg(test)]
#[path = "../tests/support/human_labels.rs"]
mod labels;

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    #[test]
    fn cleanup_diagnostics_retain_the_separate_native_cause_and_escape_residue() {
        let receipt = eml_core::CleanupReceipt {
            state: eml_core::CleanupState::Residual,
            residual_name: Some(".emlattachmentremover-\u{202e}.tmp".into()),
            native_code: Some(13),
        };
        let mut output = Vec::new();
        write_cleanup(&mut output, &receipt).unwrap();
        assert_eq!(
            std::str::from_utf8(&output).unwrap(),
            "                         [Cleanup: Residual · Native code: 13 · Residual resource: .emlattachmentremover-<U+202E>.tmp]\n"
        );
        let effect = eml_core::CleanupReceipt {
            state: eml_core::CleanupState::NotNeeded,
            residual_name: None,
            native_code: None,
        };
        let mut item = Vec::new();
        write_item_cleanup(&mut item, &effect, None).unwrap();
        assert!(item.is_empty());
        write_item_cleanup(&mut item, &effect, Some(&receipt)).unwrap();
        assert_eq!(item, output);
        item.clear();
        write_item_cleanup(&mut item, &receipt, None).unwrap();
        assert_eq!(item, output);
    }
}
