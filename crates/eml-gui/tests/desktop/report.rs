//! Exported wire bytes are checked at the wire boundary, never used to build rows.
use super::*;
use eml_protocol::records::{self, EventRecord, ItemOutcomeRecord};
use slint::Model;
fn exported(c: &DesktopController, root: &Path, name: &str) -> Vec<u8> {
    let path = root.join(name);
    c.start_export(path.clone());
    pump(c, || !c.is_busy());
    fs::read(path).unwrap()
}
fn contract_item(name: &str) -> records::ItemRecord {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../tests/contract/protocol/{name}.jsonl")),
    )
    .unwrap()
    .replace("@VERSION@", eml_core::product::VERSION);
    match records::decode_record(text.lines().nth(1).unwrap().as_bytes()).unwrap() {
        EventRecord::Item(i) => *i,
        _ => panic!("contract item expected"),
    }
}
#[test]
fn report_uses_current_protocol_from_real_core() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "one.eml", ATTACHMENT);
    write(root.path(), "plain.eml", PLAIN);
    write(root.path(), "bad.eml", b"");
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    for existing in [false, true] {
        if existing {
            c.stage(vec![root.path().to_owned()]).unwrap();
            pump(&c, || !c.is_busy());
            c.start_selection();
            pump(&c, || !c.is_busy());
        }
        let bytes = exported(
            &c,
            root.path(),
            if existing {
                "existing.jsonl"
            } else {
                "created.jsonl"
            },
        );
        records::validate_batch(&bytes).unwrap();
        let events: Vec<_> = bytes
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| records::decode_record(line).unwrap())
            .collect();
        let EventRecord::Batch(batch) = &events[0] else {
            panic!("batch header required")
        };
        assert_eq!(batch.protocol, 3);
        assert_eq!(batch.program, "emlattachmentremover");
        assert_eq!(batch.version, eml_core::product::VERSION);
        assert_eq!(batch.runs, 2);
        let EventRecord::Start(check) = &events[1] else {
            panic!("Check start required")
        };
        assert!(check.check);
        assert_eq!(check.run.kind, records::RunKind::Check);
        let EventRecord::Start(start) = &events[6] else {
            panic!("Create start required")
        };
        assert_eq!(start.total, 3);
        assert!(!start.check);
        assert_eq!(start.run.kind, records::RunKind::Create);
        assert_eq!(start.run.ordinal, 2);
        for event in &events[7..10] {
            let EventRecord::Item(item) = event else {
                panic!("terminal item required")
            };
            let source = item.source.native_absolute_path().unwrap();
            let name = source.file_name().unwrap();
            let expected = match name.to_str() {
                Some("plain.eml") => {
                    let ItemOutcomeRecord::NoChange(no_change) = &item.outcome else {
                        panic!("plain message must need no change")
                    };
                    assert_eq!(no_change.source_bytes, PLAIN.len() as u64);
                    continue;
                }
                Some("bad.eml") => {
                    let ItemOutcomeRecord::Refused(failure) = &item.outcome else {
                        panic!("non-email must be refused")
                    };
                    assert_eq!(failure.error.code, "MALFORMED");
                    assert_eq!(failure.error.phase, eml_core::ErrorPhase::Prepare);
                    continue;
                }
                _ if existing => contract_item("up-to-date-attachment"),
                _ => contract_item("created-attachment"),
            };
            let copy = item.outcome.copy().unwrap();
            let expected_copy = expected.outcome.copy().unwrap();
            assert_eq!(copy.source_bytes, expected_copy.source_bytes);
            assert_eq!(copy.copy_bytes, expected_copy.copy_bytes);
            assert_eq!(copy.size_change_bytes, expected_copy.size_change_bytes);
            assert_eq!(copy.stripped_fields, expected_copy.stripped_fields);
            assert_eq!(copy.removed.len(), expected_copy.removed.len());
            for (actual, want) in copy.removed.iter().zip(&expected_copy.removed) {
                assert_eq!(actual.section, want.section);
                assert_eq!(actual.content_type, want.content_type);
                assert_eq!(actual.filename.value(), want.filename.value());
                assert_eq!(actual.reason, want.reason);
                assert_eq!(actual.encoded_bytes, want.encoded_bytes);
            }
            if existing {
                let ItemOutcomeRecord::Verified(verified) = &item.outcome else {
                    panic!("existing copy must be verified")
                };
                let observed = &verified.existing_observation;
                assert!(observed.identity.value().is_some());
                assert_eq!(observed.bytes_equal.value(), Some(&true));
                assert!(observed.stable);
                assert_eq!(observed.address, records::Address::Verified);
                assert_eq!(
                    observed.file_sync.state,
                    records::Synchronization::NotAttempted
                );
                assert_eq!(observed.namespace_sync.required_edges, 0);
                assert!(
                    verified
                        .destination
                        .native_absolute_path()
                        .unwrap()
                        .is_file()
                );
            } else {
                let ItemOutcomeRecord::Created(created) = &item.outcome else {
                    panic!("new copy must be created")
                };
                let saved = &created.publication;
                assert!(saved.candidate_identity.value().is_some());
                assert_eq!(saved.address, records::Address::Verified);
                assert_eq!(saved.file_sync.state, records::Synchronization::Succeeded);
                assert_eq!(
                    saved.namespace_sync.state,
                    records::Synchronization::Succeeded
                );
                assert!(saved.namespace_sync.required_edges > 0);
                assert_eq!(
                    saved.namespace_sync.completed_edges,
                    saved.namespace_sync.required_edges
                );
                assert!(saved.namespace_sync.failed_edge_index.value().is_none());
                assert!(
                    created
                        .destination
                        .native_absolute_path()
                        .unwrap()
                        .is_file()
                );
            }
        }
        let EventRecord::Summary(summary) = events.last().unwrap() else {
            panic!("summary required")
        };
        assert_eq!(summary.counts.created, u32::from(!existing));
        assert_eq!(summary.counts.verified, u32::from(existing));
        assert_eq!(summary.counts.no_change, 1);
        assert_eq!(summary.counts.refused, 1);
        assert_eq!(summary.counts.failed, 0);
        assert_eq!(summary.counts.not_processed, 0);
        assert_eq!(summary.result, records::ResultValue::Failure);
        assert!(summary.collection_complete);
    }
}
#[test]
fn retained_report_bound_rejects_an_entire_oversized_write() {
    use std::io::Write;
    let mut buffer = eml_protocol::BoundedEventBuffer::new(eml_protocol::MAX_RUN_BYTES - 1);
    buffer.write_all(b"earlier complete event\n").unwrap();
    let oversized = vec![0u8; eml_protocol::MAX_RUN_BYTES];
    assert!(buffer.write_all(&oversized).is_err());
    assert_eq!(buffer.bytes(), b"earlier complete event\n");
}
#[test]
fn export_pins_exact_bytes_and_rejects_stale_panels() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml"]);
    assert!(c.window().get_view().can_export);
    let old = c.capture_export().unwrap();
    assert!(c.capture_export().is_none());
    let expected = exported_after_cancel(&c, &old, root.path());
    let cancelled = c.capture_export().unwrap();
    c.cancel_export(&cancelled);
    let current = c.capture_export().unwrap();
    let rejected = root.path().join("cancelled.jsonl");
    c.start_captured_export(cancelled, rejected.clone());
    assert!(!c.is_busy());
    assert!(!rejected.exists());
    c.cancel_export(&current);
    let old = c.capture_export().unwrap();
    c.start_over();
    let target = root.path().join("pinned.jsonl");
    c.start_captured_export(old, target.clone());
    pump(&c, || !c.is_busy());
    assert_eq!(fs::read(target).unwrap(), expected);
    assert_eq!(c.window().get_view().state, eml_gui::BatchState::Empty);
    assert!(!c.window().get_view().confirm_ingress);
    c.stage(vec![root.path().join("one.eml")]).unwrap();
    pump(&c, || !c.is_busy());
    let stale = c.capture_export().unwrap();
    let current = c.capture_export().is_none();
    assert!(current);
    c.request_quit();
    c.cancel_quit();
    c.start_captured_export(stale, root.path().join("stale.jsonl"));
    assert!(!root.path().join("stale.jsonl").exists());
}
fn exported_after_cancel(
    c: &DesktopController,
    source: &eml_gui::ReportExport,
    root: &Path,
) -> Vec<u8> {
    c.cancel_export(source);
    exported(c, root, "first.jsonl")
}
#[test]
fn report_export_is_atomic_and_preserves_approved_replacement() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml"]);
    assert_eq!(c.report_directory(), root.path());
    assert_eq!(c.saved_report_path(), None);
    let reports = root.path().join("reports");
    fs::create_dir(&reports).unwrap();
    let target = reports.join("report.jsonl");
    fs::write(&target, b"old report").unwrap();
    assert!(!c.window().get_view().export_running);
    c.start_export(target.clone());
    assert!(c.window().get_view().export_running);
    pump(&c, || !c.is_busy());
    assert!(!c.window().get_view().export_running);
    assert_eq!(c.report_directory(), reports);
    assert_eq!(c.saved_report_path().as_deref(), Some(target.as_path()));
    let bytes = fs::read(&target).unwrap();
    assert!(!bytes.is_empty());
    assert!(records::decode_record(bytes.split(|b| *b == b'\n').next().unwrap()).is_ok());
    assert!(!fs::read_dir(&reports).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".emlattachmentremover-report-")
    }));
    let refused = reports.join("cannot-replace-directory");
    fs::create_dir(&refused).unwrap();
    write(&refused, "retained", b"unchanged");
    c.start_export(refused.clone());
    pump(&c, || !c.is_busy());
    assert!(
        c.window()
            .get_view()
            .notice
            .starts_with("The report couldn’t be saved")
    );
    assert_eq!(fs::read(refused.join("retained")).unwrap(), b"unchanged");
    assert_eq!(c.saved_report_path().as_deref(), Some(target.as_path()));
    assert!(!fs::read_dir(&reports).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".emlattachmentremover-report-")
    }));
    assert_eq!(c.window().get_rows().row_count(), 1);
}

#[test]
fn all_no_change_preview_finishes_without_offering_create_and_can_save_report() {
    init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "clean.eml", PLAIN);
    let c = controller(dir.path(), eml_core::run);
    c.stage(vec![dir.path().join("clean.eml")]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 1);
    let row = c.window().get_rows().row_data(0).unwrap();
    assert_eq!(row.status, "Nothing to remove");
    c.window().invoke_select_email(row.key);
    assert_eq!(
        c.window().get_detail().sentence,
        "Nothing to remove. No copy will be made."
    );
    assert!(!c.window().get_view().can_start);
    assert!(c.window().get_view().can_export);
    let bytes = exported(&c, dir.path(), "clean.jsonl");
    let records: Vec<_> = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| records::decode_record(line).unwrap())
        .collect();
    records::validate_batch(&bytes).unwrap();
    let [
        EventRecord::Batch(batch),
        EventRecord::Start(start),
        EventRecord::Item(item),
        EventRecord::Summary(summary),
    ] = &records[..]
    else {
        panic!("expected settled preview")
    };
    assert_eq!(batch.runs, 1);
    assert!(start.check);
    assert_eq!(start.run.kind, records::RunKind::Check);
    assert!(matches!(item.outcome, ItemOutcomeRecord::NoChange(_)));
    assert_eq!(summary.counts.no_change, 1);
    assert_eq!(summary.result, records::ResultValue::Success);
    assert!(!dir.path().join("clean.attachments-removed.eml").exists());
}
