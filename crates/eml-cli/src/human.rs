//! Human rendering of core outcomes; never a GUI protocol.
use eml_core::{
    Event, EventSink,
    vocabulary::{
        BatchTotals, HeadlineMode, Outcome, OutcomeFacts, Removals, Severity, fields, format_bytes,
    },
};
use eml_protocol::{BoundedEventBuffer, MAX_LINE_BYTES};
use std::io::{self, Write};
const LABEL_WIDTH: usize = 24;
const PATH_COLUMN: usize = LABEL_WIDTH + 1;
type HumanItem = (Outcome, Removals);
pub(crate) struct HumanSink<W> {
    writer: W,
    failed: bool,
    interrupted_items: usize,
    items: Vec<HumanItem>,
    checking: bool,
}
impl<W: Write> HumanSink<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self {
            writer,
            failed: false,
            interrupted_items: 0,
            items: Vec::new(),
            checking: false,
        }
    }
    fn deliver(&mut self, bytes: &[u8], facts: Option<&OutcomeFacts>) -> io::Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()?;
        if facts.is_some_and(eml_core::vocabulary::explicitly_interrupted) {
            self.interrupted_items += 1;
        }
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
        let facts = match &event {
            Event::Item(item) => Some(OutcomeFacts::from(&item.result)),
            _ => None,
        };
        let result = (|| {
            let mut buffer = BoundedEventBuffer::new(MAX_LINE_BYTES);
            write_human(
                &mut buffer,
                &event,
                self.interrupted_items,
                &self.items,
                self.checking,
            )?;
            self.deliver(buffer.bytes(), facts.as_ref())?;
            match event {
                Event::Start(start) => self.checking = start.dry_run,
                Event::Item(item) => {
                    let data = item.result.metadata();
                    self.items.push((
                        Outcome::from(facts.as_ref().unwrap()),
                        data.map(|d| Removals::from_parts(d.removed))
                            .unwrap_or_default(),
                    ));
                }
                Event::Summary(_) => {}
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
        eml_core::vocabulary::cleanup_label(cleanup.state)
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

fn write_human(
    writer: &mut impl Write,
    event: &Event<'_>,
    interrupted_items: usize,
    items: &[HumanItem],
    checking: bool,
) -> io::Result<()> {
    match event {
        Event::Start(value) => {
            let inventory = if inventory_refusal(value.run_error.as_ref()) {
                String::new()
            } else {
                format!(" — {}", eml_core::vocabulary::email_count(value.total))
            };
            writeln!(
                writer,
                "{} {}{inventory}{}{}",
                env!("CARGO_PKG_NAME"),
                eml_core::product::VERSION_WITH_REVISION.as_str(),
                if value.dry_run {
                    " · check only, nothing is written"
                } else {
                    ""
                },
                if value.collection_complete || value.run_error.is_some() {
                    String::new()
                } else {
                    format!(" · {}", eml_core::vocabulary::COLLECTION_INCOMPLETE_NOTICE)
                }
            )?;
            if let Some(summary) = eml_core::vocabulary::skipped_summary(value.skipped) {
                writeln!(writer, "{summary}")?;
            }
            Ok(())
        }
        Event::Item(value) => write_item(writer, value),
        Event::Summary(value) => {
            let counts = value.counts();
            counts
                .failed()
                .checked_sub(interrupted_items)
                .and_then(|_| counts.not_processed().checked_add(interrupted_items))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Invalid interrupted item counts",
                    )
                })?;
            let totals = BatchTotals::from(
                items.iter().map(|&(outcome, parts)| (Some(outcome), parts)),
                counts.not_processed(),
            );
            let headline = totals.run_headline(
                if value.interrupted() {
                    HeadlineMode::Stopped
                } else if checking {
                    HeadlineMode::Check {
                        total: Some(totals.emails),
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
fn write_item(writer: &mut impl Write, value: &eml_core::ItemEvent<'_>) -> io::Result<()> {
    let facts = OutcomeFacts::from(&value.result);
    let data = value.result.metadata();
    let outcome = Outcome::from(&facts);
    let failure = match &value.result {
        eml_core::ItemResult::Failed(f) => Some(f.error()),
        _ => None,
    };
    write_label(writer, outcome.label_for(failure), value.source.display)?;
    let conflict = failure.is_some_and(|error| {
        matches!(
            error.code(),
            eml_core::ErrorCode::DestinationExists
                | eml_core::ErrorCode::DestinationCollision
                | eml_core::ErrorCode::SourceDestinationAlias
        )
    });
    if (conflict
        || (outcome.severity() != Severity::Failure && data.is_some_and(|d| !d.removed.is_empty())))
        && let Some(path) = value.destination
    {
        write!(
            writer,
            " → {}",
            eml_core::display::DisplayPath::new(path.display)
        )?;
    }
    if let Some(data) = data {
        if data.removed.is_empty() || outcome.severity() == Severity::Failure {
            write!(writer, " · {}", format_bytes(data.source_bytes))?;
        } else {
            write!(
                writer,
                " · {} · {} → {}",
                Removals::from_parts(data.removed).counts(),
                format_bytes(data.source_bytes),
                format_bytes(data.copy_bytes)
            )?;
        }
    }
    if let eml_core::ItemResult::NoChange(facts) = &value.result {
        write!(writer, " · {}", format_bytes(facts.source_bytes))?;
    }
    writeln!(writer)?;
    if let Some(data) = data {
        for part in data.removed {
            let name = eml_core::vocabulary::part_name(part);
            write!(writer, "{:PATH_COLUMN$}{name}", "")?;
            writeln!(writer, " · {}", format_bytes(part.bytes))?;
        }
    }
    if let Some(reduction) = data.and_then(|data| data.copy_size_reduction()) {
        writeln!(
            writer,
            "{:PATH_COLUMN$}{}: {}",
            "",
            fields::NET_REDUCTION,
            format_bytes(reduction)
        )?;
    }
    if let eml_core::ItemResult::Failed(failure) = &value.result {
        writeln!(
            writer,
            "{:PATH_COLUMN$}{}",
            "",
            failure.error().explanation()
        )?;
        write_error(writer, failure.error())?;
        for consequence in eml_core::vocabulary::classify(&facts).consequences {
            writeln!(writer, "{:PATH_COLUMN$}{}", "", consequence.text())?;
        }
        write_item_cleanup(writer, &facts.cleanup, failure.error().cleanup())?;
    }
    if let Some(retention) = value.result.retention() {
        for notice in eml_core::vocabulary::retention_notices(retention) {
            writeln!(writer, "{:PATH_COLUMN$}{notice}", "")?;
        }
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
    fn interruption_adjustment_commits_after_write_and_flush_only() {
        let facts = eml_core::vocabulary::OutcomeFacts {
            result: eml_core::vocabulary::ResultKind::Failed,
            error: Some(eml_core::ErrorCode::Interrupted),
            plan: None,
            publication: eml_core::vocabulary::Publication::NotPublished,
            address: eml_core::AddressState::NotChecked,
            candidate_identity_known: false,
            final_readback: None,
            file_sync: None,
            namespace_sync: eml_core::NamespaceObservation {
                receipt: None,
                required_edges: 0,
                completed_edges: 0,
                failed_edge_index: None,
            },
            cleanup: eml_core::CleanupReceipt {
                state: eml_core::CleanupState::NotNeeded,
                residual_name: None,
                native_code: None,
            },
            existing: None,
        };
        for (remaining, fail_flush) in [(Some(3), false), (None, true), (None, false)] {
            let mut sink = HumanSink::new(Writer {
                remaining,
                fail_flush,
                ..Default::default()
            });
            let delivered = sink.deliver(b"interrupted item\n", Some(&facts)).is_ok();
            assert_eq!(delivered, remaining.is_none() && !fail_flush);
            assert_eq!(sink.interrupted_items, usize::from(delivered));
        }
    }
    #[test]
    fn genuine_failure_events_do_not_adjust_human_or_json_counts() {
        let root = root();
        fs::write(
            root.path().join("a.eml"),
            b"Content-Type: multipart/mixed\r\n\r\nbroken",
        )
        .unwrap();
        let req = request(root.path(), RunMode::DryRun);
        let mut human = HumanSink::new(Vec::new());
        let outcome = run(&req, &RunControl::default(), &mut human).unwrap();
        assert_eq!(outcome.counts().failed(), 1);
        let mut inconsistent = HumanSink::new(Vec::new());
        inconsistent.interrupted_items = 2;
        assert_eq!(
            inconsistent
                .emit(Event::Summary(&outcome))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert!(inconsistent.writer.is_empty());
        assert!(inconsistent.emit(Event::Start(&start())).is_err());
        assert!(inconsistent.writer.is_empty());
        assert_eq!(human.interrupted_items, 0);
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
        assert_eq!(records[1]["status"], "failed");
        assert_eq!(records[2]["counts"]["failed"], 1);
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
            "Stopped · 1 copy saved · 1 with no removable attachments · 1 attachment · 1 not processed. Exit 130; interrupted"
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
        let mut req = request(root.path(), RunMode::DryRun);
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
        let text = String::from_utf8(sink.into_inner()).unwrap();
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{2028}'));
        assert!(!text.contains("No new copy was"));
        assert!(
            text.contains("No copies saved · 1 not processed · 1 can’t be copied.")
                && text.lines().last() == Some("Exit 1"),
            "{text}"
        );
        assert_eq!(
            fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
            b"different"
        );
        root.close().unwrap();
    }
}

fn write_label(writer: &mut impl Write, label: &str, source: &std::path::Path) -> io::Result<()> {
    write!(
        writer,
        "{:<LABEL_WIDTH$} {}",
        label,
        eml_core::display::DisplayPath::new(source)
    )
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
