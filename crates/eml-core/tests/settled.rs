//! Real core events stay typed and usable after the worker and borrowed input end.
use eml_core::{
    Event, EventSink, OutputLocation, RunControl, RunMode, RunOutcome, RunRequest, RunStart,
    SettledItem,
    catalog::{self, Outcome},
};
use std::{fs, io};
#[derive(Default)]
struct Capture {
    start: Option<RunStart>,
    items: Vec<SettledItem>,
    summary: Option<RunOutcome>,
    reject_summary: bool,
}
impl EventSink for Capture {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        match event {
            Event::Start(s) => self.start = Some(s.clone()),
            Event::Item(i) => self.items.push(i.into()),
            Event::Summary(_) if self.reject_summary => {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Event::Summary(s) => self.summary = Some(s.clone()),
        }
        Ok(())
    }
}

#[test]
fn failed_summary_delivery_prevents_complete_inventory_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let source = fs::canonicalize(root.path()).unwrap().join("mail.eml");
    fs::write(&source, b"Subject: Plain\r\n\r\nBody\r\n").unwrap();
    let request =
        RunRequest::from_absolute(vec![source], OutputLocation::BesideSource, RunMode::Check)
            .unwrap();
    let mut capture = Capture {
        reject_summary: true,
        ..Capture::default()
    };
    let outcome = eml_core::run(&request, &RunControl::default(), &mut capture).unwrap();
    assert!(capture.summary.is_none());
    assert_eq!(capture.items.len(), 1);
    assert!(outcome.collection_complete());
    assert_eq!(outcome.counts().not_processed(), 0);
    assert_eq!(
        outcome.delivery_failure().unwrap().phase(),
        eml_core::DeliveryPhase::Summary
    );
    assert!(!outcome.results_cover_inventory());
}
#[test]
fn threaded_core_retains_native_facts_and_independent_receipt_navigation() {
    let root = tempfile::tempdir().unwrap();
    // Core reports extended native paths on Windows; use the OS-native fixture root.
    let folder = fs::canonicalize(root.path()).unwrap();
    let input = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    let golden = include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml");
    fs::write(folder.join("one.eml"), input).unwrap();
    fs::write(folder.join("plain.eml"), b"Subject: Plain\r\n\r\nBody\r\n").unwrap();
    fs::write(folder.join("bad.eml"), b"").unwrap();
    let paths = ["one.eml", "plain.eml", "bad.eml"].map(|n| folder.join(n));
    for mode in [RunMode::Check, RunMode::Create, RunMode::Create] {
        let request =
            RunRequest::from_absolute(paths.to_vec(), OutputLocation::BesideSource, mode).unwrap();
        let capture = std::thread::spawn(move || {
            let mut c = Capture::default();
            let outcome = eml_core::run(&request, &RunControl::default(), &mut c).unwrap();
            assert_eq!(c.summary.as_ref().unwrap().counts(), outcome.counts());
            c
        })
        .join()
        .unwrap();
        let source = capture.items.iter().find(|i| i.source == paths[0]).unwrap();
        assert_eq!(source.source, paths[0]);
        assert_eq!(
            source.removed[0]
                .filename
                .as_ref()
                .map(|name| name.as_bytes()),
            Some(b"report.pdf".as_slice())
        );
        assert_eq!(
            source.copy_size_reduction(),
            Some((input.len() - golden.len()) as u64)
        );
        assert!(source.copy_size_reduction().unwrap() > 0);
        let plain = capture.items.iter().find(|i| i.source == paths[1]).unwrap();
        assert_eq!(plain.outcome(), eml_core::catalog::Outcome::NoChange);
        if mode == RunMode::Check {
            assert_eq!(source.outcome(), Outcome::Ready);
            assert!(source.reveal_path().is_none());
        } else {
            assert_eq!(
                source.reveal_path(),
                Some(folder.join("one.attachments-removed.eml").as_path())
            );
        }
        let failure = capture
            .items
            .iter()
            .find(|i| i.source == paths[2])
            .unwrap()
            .failure
            .as_ref()
            .unwrap();
        assert_eq!(failure.code(), eml_core::ErrorCode::Malformed);
        assert_eq!(failure.phase(), eml_core::ErrorPhase::Prepare);
        assert!(capture.summary.as_ref().unwrap().results_cover_inventory());
        assert_eq!(capture.summary.as_ref().unwrap().totals().emails, 3);
        assert!(catalog::can_offer_copy(
            capture.items.iter().map(SettledItem::outcome),
            None
        ));
        assert_eq!(
            capture.start.unwrap().unreported_item_count(
                capture.items.len(),
                capture.summary.as_ref(),
                true
            ),
            None
        );
    }
    assert_eq!(
        fs::read(folder.join("one.attachments-removed.eml")).unwrap(),
        include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml")
    );
}
#[test]
fn incomplete_counts_and_invalid_admission_keep_typed_causes() {
    let start = RunStart {
        known: Default::default(),
        skipped: Default::default(),
        run_error: None,
        output_unavailable: false,
        total: 3,
        selected_paths: 3,
        email_count: 3,
        check: false,
        collection_complete: true,
    };
    assert_eq!(start.unreported_item_count(1, None, false), None);
    assert_eq!(start.unreported_item_count(1, None, true), Some(2));
    assert_eq!(start.unreported_item_count(4, None, true), None);
    let e = eml_core::InvalidRequest::OutputDirectory {
        link: false,
        path: std::path::PathBuf::from("/save"),
        error: io::Error::from_raw_os_error(13),
    }
    .into_failure();
    assert_eq!(e.code(), eml_core::ErrorCode::BindFailed);
    assert_eq!(
        e.native_diagnostic(),
        Some(eml_core::NativeDiagnostic::OsCode(13))
    );
    let e = eml_core::OperationFailure::delivery(io::Error::from_raw_os_error(32));
    assert_eq!(e.code(), eml_core::ErrorCode::OutputFailed);
    assert_eq!(e.phase(), eml_core::ErrorPhase::Delivery);
}

#[test]
fn check_counts_only_observed_plan_actions() {
    use catalog::{BatchTotals, PlanCounts};
    use eml_core::PlanAction::*;

    for (actions, expected, labels) in [
        (
            vec![Create, Create],
            (2, 0, 0),
            vec!["2 new copies planned"],
        ),
        (
            vec![VerifyExisting],
            (0, 1, 0),
            vec!["1 existing copy to verify"],
        ),
        (
            vec![Create, VerifyExisting],
            (1, 1, 0),
            vec!["1 new copy planned", "1 existing copy to verify"],
        ),
        (
            vec![DeferredDestination],
            (0, 0, 1),
            vec!["1 copy awaiting save folder"],
        ),
        (vec![], (0, 0, 0), vec![]),
    ] {
        let mut totals = BatchTotals::from([], 3);
        for action in actions {
            totals.plans.observe(action);
        }
        let PlanCounts {
            create,
            verify,
            deferred,
        } = totals.plans;
        assert_eq!((create, verify, deferred), expected);
        let mut parts = totals.check_headline(None, None).parts;
        assert_eq!(parts.pop().as_deref(), Some("3 not processed"));
        assert_eq!(parts, labels);
    }
}

#[test]
fn pending_copy_preview_blocks_on_a_real_empty_run_even_with_output_available() {
    use eml_core::{CopyAvailability, CopyPreview, ErrorCode};
    let root = tempfile::tempdir().unwrap();
    let source = fs::canonicalize(root.path()).unwrap();
    let request =
        RunRequest::from_absolute(vec![source], OutputLocation::BesideSource, RunMode::Check)
            .unwrap();
    let mut capture = Capture::default();
    eml_core::run(&request, &RunControl::default(), &mut capture).unwrap();
    let start = capture.start.as_ref().unwrap();
    assert!(!start.output_unavailable);
    assert_eq!(
        start.run_error.as_ref().unwrap().code(),
        ErrorCode::NoInputs
    );
    assert_eq!(
        CopyPreview::Pending(Some(start)).availability(true, false, Some(start), None),
        CopyAvailability::BlockedPreview
    );
}

#[test]
fn copy_offer_uses_observed_preview_and_save_folder_facts() {
    use eml_core::{CopyAvailability as Availability, CopyPreview, RunStart};
    let start = RunStart {
        known: Default::default(),
        skipped: Default::default(),
        run_error: None,
        output_unavailable: false,
        check: true,
        total: 1,
        selected_paths: 1,
        email_count: 1,
        collection_complete: true,
    };
    assert_eq!(
        CopyPreview::Pending(None).availability(true, false, None, None),
        Availability::Available
    );
    assert_eq!(
        CopyPreview::Pending(None).availability(true, true, None, None),
        Availability::AwaitingSaveFolder
    );
    assert_eq!(
        CopyPreview::Pending(Some(&start)).availability(true, true, Some(&start), None),
        Availability::Available
    );
    assert_eq!(
        CopyPreview::Retry.availability(false, false, None, None),
        Availability::NoSelection
    );
    assert_eq!(
        CopyPreview::Retry.availability(true, true, None, None),
        Availability::Available
    );
    let unavailable = RunStart {
        known: Default::default(),
        skipped: Default::default(),
        output_unavailable: true,
        ..start.clone()
    };
    assert_eq!(
        CopyPreview::Retry.availability(true, true, Some(&unavailable), None),
        Availability::SaveFolderUnavailable
    );
    assert_eq!(
        CopyPreview::Settled(&[], None).availability(true, false, Some(&start), None),
        Availability::NoActionableItems
    );
    assert_eq!(
        CopyPreview::Inactive.availability(true, false, Some(&start), None),
        Availability::Inactive
    );
}
