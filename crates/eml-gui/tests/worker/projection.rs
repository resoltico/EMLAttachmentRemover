//! Presentation of retained core facts, including receipts hard to induce via I/O.
use super::*;
use crate::present::RowPresentation;
use crate::{
    present::{Row, RowStatus},
    state::{Kind, Slot},
};
use eml_core::{
    AddressState, CleanupReceipt, CleanupState, ErrorCode, NamespaceObservation, PlanAction,
    SyncMethod, SyncReceipt, SyncState,
    catalog::{ExistingFacts, Outcome, OutcomeFacts, Publication, ResultKind},
};
use slint::{ComponentHandle, Model};

#[test]
fn dropping_a_worker_requests_stop_in_both_operation_modes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sample.eml");
    for (mode, thread_name) in [
        (eml_core::RunMode::Check, "eml-check"),
        (eml_core::RunMode::Create, "eml-create"),
    ] {
        let request = RunRequest::from_absolute(
            vec![path.clone()],
            eml_core::OutputLocation::BesideSource,
            mode,
        )
        .unwrap();
        let deadline = std::time::Duration::from_secs(2);
        let (release, proceed) = mpsc::channel();
        let proceed = std::sync::Mutex::new(proceed);
        let (send, receive) = mpsc::channel();
        let runner = Arc::new(
            move |_: &RunRequest, control: &RunControl, _: &mut RunSink| {
                proceed.lock().unwrap().recv_timeout(deadline).unwrap();
                send.send((
                    control.is_stopped(),
                    thread::current().name().unwrap().to_owned(),
                ))
                .unwrap();
                Err(InvalidRequest::CheckModeRequired)
            },
        );
        let worker = WorkerRun::start(runner, request).unwrap();
        drop(worker);
        release.send(()).unwrap();
        assert_eq!(
            receive.recv_timeout(deadline).unwrap(),
            (true, thread_name.to_owned())
        );
    }
}

fn observation(outcome: Outcome, root: &std::path::Path, name: &str) -> SettledItem {
    let synced = SyncReceipt {
        method: SyncMethod::Fsync,
        state: SyncState::Succeeded,
        native_code: None,
    };
    let mut facts = OutcomeFacts {
        result: ResultKind::Planned,
        plan: Some(PlanAction::Create),
        publication: Publication::NotPublished,
        address: AddressState::NotChecked,
        candidate_identity_known: false,
        final_readback: None,
        file_sync: None,
        namespace_sync: NamespaceObservation {
            receipt: None,
            required_edges: 0,
            completed_edges: 0,
            failed_edge_index: None,
        },
        cleanup: CleanupReceipt {
            state: CleanupState::NotNeeded,
            residual_name: None,
            native_code: None,
        },
        existing: None,
        error: None,
    };
    let mut removed = vec![eml_core::RemovedPart {
        section: "2".into(),
        content_type: "application/pdf".into(),
        filename: Some("report.pdf".into()),
        bytes: 500,
        decoded_bytes: None,
        sha256_decoded: None,
        reason: eml_core::RemovalReason::Attachment,
    }];
    match outcome {
        Outcome::Ready => {}
        Outcome::NoChange => {
            facts.result = ResultKind::NoChange;
            facts.plan = None;
            removed.clear();
        }
        Outcome::CopySaved | Outcome::NeedsChecking => {
            facts.result = if outcome == Outcome::NeedsChecking {
                ResultKind::Failed
            } else {
                ResultKind::Created
            };
            facts.plan = None;
            facts.publication = Publication::Published;
            facts.address = AddressState::Verified;
            facts.candidate_identity_known = true;
            facts.final_readback = Some(true);
            facts.file_sync = Some(synced);
            facts.namespace_sync = NamespaceObservation {
                receipt: Some(synced),
                required_edges: 1,
                completed_edges: 1,
                failed_edge_index: None,
            };
            facts.cleanup.state = CleanupState::Complete;
            if outcome == Outcome::NeedsChecking {
                facts.error = Some(ErrorCode::FileSyncFailed);
                facts.file_sync = None;
            }
        }
        Outcome::AlreadyExists | Outcome::WillVerify | Outcome::CopyUnverified => {
            facts.result = match outcome {
                Outcome::AlreadyExists => ResultKind::Existing,
                Outcome::CopyUnverified => ResultKind::Failed,
                _ => ResultKind::Planned,
            };
            if outcome == Outcome::CopyUnverified {
                facts.error = Some(ErrorCode::AddressUnverified);
            }
            facts.plan = if outcome == Outcome::WillVerify {
                Some(PlanAction::VerifyExisting)
            } else {
                None
            };
            facts.existing = Some(ExistingFacts {
                identity_known: true,
                bytes_equal: Some(true),
                stable: true,
                address: match outcome {
                    Outcome::AlreadyExists => AddressState::Verified,
                    Outcome::CopyUnverified => AddressState::Unknown,
                    _ => AddressState::NotChecked,
                },
                file_sync: None,
                namespace_sync: NamespaceObservation {
                    receipt: None,
                    required_edges: 0,
                    completed_edges: 0,
                    failed_edge_index: None,
                },
            });
        }
        Outcome::Unknown => {
            facts.result = ResultKind::Failed;
            facts.plan = None;
            facts.publication = Publication::Unknown;
        }
        Outcome::NotProcessed | Outcome::Stopped => {
            facts.result = ResultKind::Failed;
            facts.plan = None;
            facts.error = Some(ErrorCode::Interrupted);
        }
        Outcome::Failed(code) => {
            facts.result = ResultKind::Failed;
            facts.plan = None;
            facts.error = Some(code);
            removed.clear();
        }
    }
    SettledItem {
        index: 0,
        source: root.join(name),
        destination: (outcome != Outcome::NoChange)
            .then(|| root.join(name).with_extension("attachments-removed.eml")),
        facts,
        removal_count: removed.len(),
        removed_bytes: Some(removed.iter().map(|p| p.bytes).sum()),
        removed,
        source_bytes: Some(1000),
        copy_bytes: (outcome != Outcome::NoChange).then_some(500),
        retention: Some(eml_core::Retention::default()),
        kept: Vec::new(),
        kept_count: 0,
        attachments_kept: false,
        note: None,
        failure: None,
        section: None,
    }
}
fn view(items: Vec<SettledItem>, kind: Kind) -> Rc<crate::DesktopController> {
    let root = tempfile::tempdir().unwrap();
    let c = crate::DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        crate::preferences::Preferences::load(root.path().join("preferences.json")),
    )
    .unwrap();
    let paths = items.iter().map(|i| i.source.clone()).collect();
    let total = items.len();
    let report = ReportHandle(Rc::new(RefCell::new(RunReport {
        start: Some(RunStart {
            known: Default::default(),
            skipped: Default::default(),
            run_error: None,
            output_unavailable: false,
            check: kind == Kind::Check,
            total,
            selected_paths: total,
            email_count: total,
            collection_complete: true,
        }),
        items,
        copying: None,
        summary: None,
        settled: true,
    })));
    let completion = WorkerCompletion {
        state: WorkerState::Completed,
        failure: None,
        report: report.clone(),
        capture: ReportCapture::Unavailable,
        approval: None,
    };
    let slot = Some(Slot {
        generation: 1,
        report: Some(report),
        completion: Some(completion),
        launch_error: false,
        stopped: false,
    });
    {
        let mut r = c.runtime.borrow_mut();
        r.batch.inputs = paths;
        if kind == Kind::Check {
            r.batch.check = slot;
        } else {
            r.batch.create = slot;
        }
    }
    c.window().show().unwrap();
    c.refresh();
    c
}
#[test]
fn every_core_outcome_and_error_label_reaches_the_view() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let mut create = vec![Outcome::CopySaved, Outcome::AlreadyExists, Outcome::Stopped];
    create.extend(ErrorCode::ALL.iter().copied().map(|code| {
        if code == ErrorCode::Interrupted {
            Outcome::Stopped
        } else {
            Outcome::Failed(code)
        }
    }));
    for (kind, outcomes) in [
        (
            Kind::Check,
            vec![Outcome::Ready, Outcome::NoChange, Outcome::WillVerify],
        ),
        (Kind::Create, create),
        (Kind::Create, vec![Outcome::NeedsChecking]),
        (Kind::Create, vec![Outcome::Unknown]),
    ] {
        let items = outcomes
            .iter()
            .enumerate()
            .map(|(index, &outcome)| {
                let mut item = observation(outcome, root.path(), &format!("mail-{index}.eml"));
                item.index = index;
                assert_eq!(item.outcome(), outcome);
                item
            })
            .collect();
        let c = view(items, kind);
        assert_eq!(c.window().get_rows().row_count(), outcomes.len());
        for (index, outcome) in outcomes.into_iter().enumerate() {
            let row = c.window().get_rows().row_data(index).unwrap();
            assert_eq!(row.status, outcome.short_label_for(None));
            let tone = match outcome {
                Outcome::Ready | Outcome::WillVerify => crate::Tone::Accent,
                Outcome::NoChange | Outcome::Stopped | Outcome::NotProcessed => crate::Tone::Muted,
                Outcome::CopySaved | Outcome::AlreadyExists => crate::Tone::Ok,
                Outcome::NeedsChecking | Outcome::CopyUnverified | Outcome::Unknown => {
                    crate::Tone::Warn
                }
                Outcome::Failed(_) => crate::Tone::Bad,
            };
            assert_eq!(row.tone, tone);
            c.window().invoke_select_email(row.key);
            let explanation = match kind {
                Kind::Check => outcome.check_explanation(),
                Kind::Create => outcome.explanation(),
            };
            assert!(c.window().get_detail().sentence.starts_with(explanation));
            assert!(c.clipboard_text().unwrap().contains(outcome.label()));
            if matches!(outcome, Outcome::NeedsChecking | Outcome::Unknown) {
                assert_eq!(c.window().get_view().title, "Finished");
            }
        }
    }
}
#[test]
fn rows_follow_core_indices_not_filename_or_arrival_order() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let names = ["mail10.eml", "mail2.eml", "mail1.eml"];
    let mut items: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let mut i = observation(Outcome::Ready, root.path(), name);
            i.index = index;
            i
        })
        .collect();
    items.swap(0, 2);
    let c = view(items, Kind::Check);
    let actual: Vec<_> = c
        .window()
        .get_rows()
        .iter()
        .map(|r| r.name.to_string())
        .collect();
    assert_eq!(actual, names);
    assert_eq!(c.window().get_view().state, crate::BatchState::Ready);
    assert_eq!(c.window().get_view().selected_index, -1);
    assert!(c.window().get_rows().iter().all(|row| !row.selected));
    let selected = c.window().get_rows().row_data(1).unwrap().key;
    c.window().invoke_select_email(selected.clone());
    assert_eq!(c.window().get_view().selected_index, 1);
    let mut r = c.runtime.borrow_mut();
    let report = r.batch.check.as_ref().unwrap().report.as_ref().unwrap();
    report.0.borrow_mut().items.swap(0, 1);
    r.batch.touch();
    drop(r);
    c.refresh();
    assert_eq!(
        c.window()
            .get_rows()
            .iter()
            .find(|r| r.selected)
            .unwrap()
            .key,
        selected
    );
}
#[test]
fn receipts_govern_reveal_and_cleanup_details_keep_native_facts() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    for (outcome, expected) in [
        (Outcome::CopySaved, true),
        (Outcome::AlreadyExists, true),
        (Outcome::NeedsChecking, false),
        (Outcome::Unknown, false),
        (Outcome::Failed(ErrorCode::ReadFailed), false),
    ] {
        let c = view(
            vec![observation(outcome, root.path(), "mail.eml")],
            Kind::Create,
        );
        c.window()
            .invoke_select_email(c.window().get_rows().row_data(0).unwrap().key);
        assert_eq!(c.window().get_detail().can_show_copy, expected);
        assert_eq!(c.selected_copy().is_some(), expected);
    }
    let mut item = observation(Outcome::NeedsChecking, root.path(), "mail.eml");
    item.facts.cleanup = CleanupReceipt {
        state: CleanupState::Residual,
        residual_name: Some(".emlattachmentremover-\n\u{202e}.tmp".into()),
        native_code: Some(13),
    };
    let c = view(vec![item], Kind::Create);
    c.window()
        .invoke_select_email(c.window().get_rows().row_data(0).unwrap().key);
    let text = c.clipboard_text().unwrap();
    assert!(text.contains("A temporary file was left behind. Its name is in the details."));
    assert!(text.contains("Cleanup: Residual\nNative code: 13\nResidual resource: .emlattachmentremover-<U+000A><U+202E>.tmp"));
    assert!(!c.window().get_detail().can_show_copy);
}
#[test]
fn core_consequences_are_shared_by_details_and_copy_details() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    for (outcome, expected) in [
        (
            Outcome::NeedsChecking,
            "The copy was written, but saving it to disk couldn’t be confirmed. Check the copy before running again.",
        ),
        (
            Outcome::Unknown,
            "A copy may have been written. Check the destination before running again.",
        ),
        (
            Outcome::CopyUnverified,
            "The bytes matched during comparison, but the copy at the requested path couldn’t be verified.",
        ),
    ] {
        let item = observation(outcome, root.path(), "mail.eml");
        let status = RowStatus::Settled(item.outcome());
        let row = Row {
            key: item.source.clone(),
            copy: None,
            historical: false,
            changed_after_check: false,
            item,
            kind: Kind::Create,
            status,
        };
        assert!(row.details().contains(expected));
        if outcome == Outcome::CopyUnverified {
            assert!(!row.size_text().contains('→'));
            assert!(
                !row.details()
                    .contains(eml_core::catalog::fields::COPY_BYTES)
            );
        }
    }
    let mut item = observation(Outcome::NeedsChecking, root.path(), "mail.eml");
    item.facts.cleanup = CleanupReceipt {
        state: CleanupState::Complete,
        residual_name: None,
        native_code: Some(5),
    };
    let row = Row {
        key: item.source.clone(),
        copy: None,
        historical: false,
        changed_after_check: false,
        item,
        kind: Kind::Create,
        status: RowStatus::Settled(Outcome::NeedsChecking),
    };
    assert!(row.details().contains(
        "A temporary file was removed, but the system reported an error. See the details."
    ));
}
#[test]
fn unobserved_replacement_does_not_reuse_the_preview_notice() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let mut item = observation(Outcome::Ready, root.path(), "mail.eml");
    item.kept.push(eml_core::KeptPart {
        section: "2".into(),
        content_type: "image/png".into(),
        filename: Some(eml_core::Filename::from("display-image.png")),
        encoded_bytes: 300,
        reason: eml_core::KeepReason::Referenced,
    });
    item.kept_count = 1;
    let mut row = Row {
        key: item.source.clone(),
        item,
        kind: Kind::Check,
        status: RowStatus::Settled(Outcome::Ready),
        copy: None,
        historical: false,
        changed_after_check: false,
    };
    assert!(row.details().contains("display-image.png"));
    row.status = RowStatus::Settled(Outcome::Unknown);
    let text = row.details();
    assert!(text.contains(Outcome::Unknown.explanation()));
    assert!(!text.contains("display-image.png"));
}
#[test]
fn row_size_and_missing_wording_stay_independent_of_protocol() {
    let root = tempfile::tempdir().unwrap();
    let item = observation(Outcome::Ready, root.path(), "mail.eml");
    let mut row = Row {
        key: item.source.clone(),
        item,
        kind: Kind::Check,
        status: RowStatus::Missing,
        copy: None,
        historical: false,
        changed_after_check: false,
    };
    assert_eq!(row.label(), "No longer found");
    assert_eq!(row.size_text(), "1.0 kB");
    row.status = RowStatus::Settled(Outcome::Ready);
    assert_eq!(row.size_text(), "1.0 kB → 500 B");
    row.item.removed.clear();
    assert_eq!(row.size_text(), "1.0 kB → 500 B");
    row.item.removal_count = 0;
    assert_eq!(row.size_text(), "1.0 kB");
    row.item.source_bytes = None;
    assert_eq!(row.size_text(), "—");
}

#[test]
fn report_capture_limit_keeps_later_observations_and_disables_export_for_the_create() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let inputs = ["first.eml", "second.eml"].map(|name| root.path().join(name));
    for input in &inputs {
        std::fs::write(
            input,
            include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
        )
        .unwrap();
    }
    let c = crate::DesktopController::new(
        |request, control, sink| {
            if request.mode == eml_core::RunMode::Create {
                sink.json = Ok(JsonSink::new(BoundedEventBuffer::new(256)));
            }
            eml_core::run(request, control, sink)
        },
        root.path().to_owned(),
        crate::preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    c.window().show().unwrap();
    c.stage(inputs.into()).unwrap();
    let settle = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while c.is_busy() {
            c.tick();
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
    };
    settle();
    assert!(
        c.can_save_report(),
        "The previous check has a complete report"
    );
    c.start_selection();
    settle();
    let runtime = c.runtime.borrow();
    let completion = runtime
        .batch
        .create
        .as_ref()
        .unwrap()
        .completion
        .as_ref()
        .unwrap();
    assert_eq!(completion.state, WorkerState::Completed);
    assert!(completion.failure.is_none());
    assert!(matches!(completion.capture, ReportCapture::Failed));
    completion.report.with_report(|r| {
        assert_eq!(r.items().len(), 2);
        for item in r.items() {
            assert_eq!(item.outcome(), Outcome::CopySaved);
            assert!(item.reveal_path().is_some());
        }
        assert_eq!(r.summary().unwrap().counts().created(), 2);
        assert!(r.summary().unwrap().delivery_failure().is_none());
        assert_eq!(r.settled_totals().unwrap().emails, 2);
    });
    drop(runtime);
    assert!(
        !c.can_save_report(),
        "A failed create capture cannot fall back to a check"
    );
    assert!(c.capture_export().is_none());
    assert_eq!(
        c.window().get_view().footer_notice,
        eml_core::catalog::REPORT_CAPTURE_FAILED
    );
}

#[test]
fn closed_primary_receiver_fails_delivery_before_adding_report_bytes() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("mail.eml");
    std::fs::write(&source, b"Subject: Receipt\r\n\r\nBody\r\n").unwrap();
    let request = RunRequest::from_absolute(
        vec![source],
        eml_core::OutputLocation::BesideSource,
        eml_core::RunMode::Create,
    )
    .unwrap();
    let (sender, receiver) = mpsc::channel();
    drop(receiver);
    let mut sink = RunSink {
        sender,
        json: Ok(JsonSink::new(BoundedEventBuffer::new(4096))),
        start_delivered: false,
        summary_delivered: false,
    };
    let outcome = eml_core::run(&request, &RunControl::default(), &mut sink).unwrap();
    let failure = outcome.delivery_failure().unwrap();
    assert_eq!(failure.phase(), eml_core::DeliveryPhase::Start);
    assert_eq!(failure.error().kind(), io::ErrorKind::BrokenPipe);
    assert!(sink.json.unwrap().into_inner().into_bytes().is_empty());
    assert!(!root.path().join("mail.attachments-removed.eml").exists());
}

#[derive(Clone, Copy)]
enum IncompleteDelivery {
    OmitStart,
    OmitSummary,
    DisconnectAtSummary,
}

struct IncompleteSink<'a> {
    sink: &'a mut RunSink,
    mode: IncompleteDelivery,
}
impl EventSink for IncompleteSink<'_> {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        match (self.mode, &event) {
            (IncompleteDelivery::OmitStart, Event::Start(_))
            | (IncompleteDelivery::OmitSummary, Event::Summary(_)) => return Ok(()),
            (IncompleteDelivery::DisconnectAtSummary, Event::Summary(_)) => {
                let (sender, receiver) = mpsc::channel();
                drop(receiver);
                // Keep the worker's original receiver for previously delivered
                // facts. Use a disconnected primary sender for this delivery.
                self.sink.sender = sender;
            }
            _ => {}
        }
        self.sink.emit(event)
    }
}

fn assert_incomplete_create(mode: IncompleteDelivery) {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("mail.eml");
    std::fs::write(
        &source,
        include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
    )
    .unwrap();
    let c = crate::DesktopController::new(
        move |request, control, sink| {
            if request.mode == eml_core::RunMode::Check {
                eml_core::run(request, control, sink)
            } else {
                eml_core::run(request, control, &mut IncompleteSink { sink, mode })
            }
        },
        root.path().to_owned(),
        crate::preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    c.window().show().unwrap();
    c.stage(vec![source]).unwrap();
    let settle = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while c.is_busy() {
            c.tick();
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
    };
    settle();
    assert!(c.can_save_report(), "The check has a complete report");
    c.start_selection();
    settle();

    let runtime = c.runtime.borrow();
    let completion = runtime
        .batch
        .create
        .as_ref()
        .unwrap()
        .completion
        .as_ref()
        .unwrap();
    assert_eq!(completion.state, WorkerState::Incomplete);
    assert!(matches!(completion.capture, ReportCapture::Unavailable));
    let disconnected = matches!(mode, IncompleteDelivery::DisconnectAtSummary);
    assert_eq!(
        completion.failure.as_ref().map(OperationFailure::code),
        disconnected.then_some(ErrorCode::OutputFailed)
    );
    if let Some(failure) = &completion.failure {
        assert_eq!(
            failure.native_error().unwrap().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
    completion.report.with_report(|report| {
        let only_start_missing = matches!(mode, IncompleteDelivery::OmitStart);
        assert_eq!(report.start().is_some(), !only_start_missing);
        assert_eq!(report.summary().is_some(), only_start_missing);
        if let Some(summary) = report.summary() {
            assert_eq!(summary.counts().created(), 1);
            assert!(summary.delivery_failure().is_none());
        }
        let [item] = report.items() else {
            panic!("Keep the delivered item");
        };
        assert_eq!(item.outcome(), Outcome::CopySaved);
        assert_eq!(
            item.reveal_path(),
            Some(root.path().join("mail.attachments-removed.eml").as_path())
        );
    });
    drop(runtime);
    assert!(!c.can_save_report());
    assert!(c.capture_export().is_none());
}

#[test]
fn runner_returning_without_a_typed_start_cannot_export() {
    assert_incomplete_create(IncompleteDelivery::OmitStart);
}

#[test]
fn runner_returning_without_a_typed_summary_cannot_export() {
    assert_incomplete_create(IncompleteDelivery::OmitSummary);
}

#[test]
fn failed_primary_summary_delivery_preserves_item_and_disables_export() {
    assert_incomplete_create(IncompleteDelivery::DisconnectAtSummary);
}

#[test]
fn row_attachment_evidence_controls_chips_size_and_accessible_count() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let part = observation(Outcome::Ready, root.path(), "sample.eml")
        .removed
        .pop()
        .unwrap();
    let mut items = Vec::new();
    for (index, (outcome, count, source_known, copy_known)) in [
        (Outcome::NoChange, 0, true, false),
        (Outcome::Ready, 2, true, true),
        (Outcome::Ready, 3, true, true),
        (Outcome::Failed(ErrorCode::ReadFailed), 3, true, true),
        (Outcome::Ready, 1, false, true),
        (Outcome::Ready, 1, true, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut item = observation(outcome, root.path(), &format!("mail-{index}.eml"));
        item.index = index;
        item.removed = vec![part.clone(); count];
        item.removal_count = count;
        item.source_bytes = source_known.then_some(1000);
        item.copy_bytes = copy_known.then_some(500);
        items.push(item);
    }
    let c = view(items, Kind::Check);
    for (index, (chips, first, second, more, reduction, count)) in [
        (false, "None", "", "", false, "0 attachments"),
        (true, "report.pdf", "report.pdf", "", true, "2 attachments"),
        (
            true,
            "report.pdf",
            "report.pdf",
            "+1",
            true,
            "3 attachments",
        ),
        (
            true,
            "report.pdf",
            "report.pdf",
            "+1",
            false,
            "3 attachments",
        ),
        (true, "report.pdf", "", "", false, "Attachments are unknown"),
        (true, "report.pdf", "", "", false, "1 attachment"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = c.window().get_rows().row_data(index).unwrap();
        assert_eq!(row.has_chips, chips);
        assert_eq!(row.chip1, first);
        assert_eq!(row.chip2, second);
        assert_eq!(row.more, more);
        assert_eq!(row.size_reduction_known, reduction);
        assert_eq!(row.copy_size.as_str(), if reduction { "500 B" } else { "" });
        assert_eq!(row.description.contains('→'), reduction);
        assert!(row.accessible_label.contains(count));
        assert!(!row.description.contains(count));
    }
    let row = c.window().get_rows().row_data(1).unwrap();
    c.window().invoke_select_email(row.key);
    let parts = c.window().get_detail().parts;
    assert_eq!(parts.row_count(), 2);
    let part = parts.row_data(0).unwrap();
    assert_eq!(part.name, "report.pdf");
    assert_eq!(part.kind, "application/pdf");
    assert_eq!(part.size, "500 B");
}

use i_slint_core::model::{ModelChangeListener, ModelChangeListenerContainer};
use std::{cell::RefCell, pin::Pin};

#[derive(Debug, PartialEq, Eq)]
enum Change {
    Updated(usize),
    Added,
    Removed,
    Reset,
}
#[derive(Default)]
struct Observed(RefCell<Vec<Change>>);
impl ModelChangeListener for Observed {
    fn row_changed(self: Pin<&Self>, row: usize) {
        self.0.borrow_mut().push(Change::Updated(row));
    }
    fn row_added(self: Pin<&Self>, _: usize, _: usize) {
        self.0.borrow_mut().push(Change::Added);
    }
    fn row_removed(self: Pin<&Self>, _: usize, _: usize) {
        self.0.borrow_mut().push(Change::Removed);
    }
    fn reset(self: Pin<&Self>) {
        self.0.borrow_mut().push(Change::Reset);
    }
}

#[test]
fn refresh_updates_a_matching_row_without_structural_notifications() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let item = observation(Outcome::Ready, root.path(), "sample.eml");
    let source = item.source.clone();
    let controller = view(vec![item], Kind::Check);
    assert_eq!(controller.model.row_count(), 1);
    let listener = Box::pin(ModelChangeListenerContainer::<Observed>::default());
    controller
        .model
        .model_tracker()
        .attach_peer(listener.as_ref().model_peer());

    controller.refresh();
    assert!(listener.as_ref().get().0.borrow().is_empty());
    controller
        .runtime
        .borrow_mut()
        .presentation
        .select(Some(source));
    controller.tick();
    assert_eq!(
        *listener.as_ref().get().0.borrow(),
        vec![Change::Updated(0)]
    );
    assert!(controller.model.row_data(0).unwrap().selected);
}

#[test]
fn problem_filter_requires_a_problem_and_an_unlocked_controller() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    for (outcome, available) in [
        (Outcome::Ready, false),
        (Outcome::Failed(ErrorCode::ReadFailed), true),
    ] {
        let controller = view(
            vec![observation(outcome, root.path(), "sample.eml")],
            Kind::Check,
        );
        assert_eq!(controller.can_filter(), available);
        controller.runtime.borrow_mut().quit = true;
        assert!(!controller.can_filter());
    }
}

#[test]
fn keyboard_navigation_starts_at_the_correct_edge_and_moves_from_the_selected_row() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let names = ["a.eml", "b.eml", "c.eml"];
    let items = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let mut item = observation(Outcome::Ready, root.path(), name);
            item.index = index;
            item
        })
        .collect();
    let controller = view(items, Kind::Check);
    for (selected, delta, edge, expected) in [
        (None, 1, 0, "a.eml"),
        (None, -1, 0, "c.eml"),
        (None, 2, 0, "b.eml"),
        (None, -2, 0, "b.eml"),
        (Some("b.eml"), 1, 0, "c.eml"),
        (Some("b.eml"), -1, 0, "a.eml"),
        (Some("a.eml"), -1, 0, "a.eml"),
        (Some("c.eml"), 1, 0, "c.eml"),
        (Some("b.eml"), 0, 1, "c.eml"),
        (Some("b.eml"), 0, -1, "a.eml"),
    ] {
        controller
            .runtime
            .borrow_mut()
            .presentation
            .select(selected.map(|name| root.path().join(name)));
        controller.navigate(delta, edge);
        assert_eq!(
            controller.runtime.borrow().presentation.selected.as_deref(),
            Some(root.path().join(expected).as_path()),
            "selected={selected:?}, delta={delta}, edge={edge}"
        );
    }
}

#[test]
fn preview_headline_distinguishes_partial_known_count_from_no_observation() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let controller = view(
        vec![observation(Outcome::Ready, root.path(), "sample.eml")],
        Kind::Check,
    );
    let runtime = controller.runtime.borrow();
    assert_eq!(runtime.batch.state(), crate::state::State::Ready);
    let totals = eml_core::catalog::BatchTotals::from([], 0);
    for (inventory, title) in [
        (None, "Emails not checked"),
        (Some((0, false)), "Emails not checked"),
        (Some((2, false)), "2 emails"),
        (Some((2, true)), "2 emails"),
    ] {
        let header = crate::wording::header(
            &runtime.batch,
            runtime.batch.view().problem_count,
            &totals,
            inventory,
            0,
            None,
            0,
        );
        assert_eq!(header.title, title, "{inventory:?}");
    }
}

#[test]
fn document_ingress_confirms_an_admissible_replacement_of_an_unsaved_report() {
    use std::time::{Duration, Instant};
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let incoming = root.path().join("new.eml");
    let old = root.path().join("old.eml");
    std::fs::write(
        &old,
        include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
    )
    .unwrap();
    let launch = || {
        crate::DesktopController::new(
            eml_core::run,
            root.path().to_owned(),
            crate::preferences::Preferences::load(root.path().join("settings")),
        )
        .unwrap()
    };
    let settle = |controller: &crate::DesktopController| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while controller.is_busy() {
            assert!(Instant::now() < deadline);
            controller.tick();
            std::thread::yield_now();
        }
    };
    let completed = launch();
    completed.stage(vec![old.clone()]).unwrap();
    settle(&completed);
    completed.start_selection();
    settle(&completed);
    completed.open_documents(Vec::new());
    assert!(!completed.ui.get_view().confirm_ingress);
    completed.runtime.borrow_mut().quit = true;
    completed.open_documents(vec![incoming.clone()]);
    assert!(!completed.ui.get_view().confirm_ingress);
    completed.runtime.borrow_mut().quit = false;
    completed.open_documents(vec![incoming.clone()]);
    assert!(completed.ui.get_view().confirm_ingress);

    let checked = launch();
    checked.stage(vec![old]).unwrap();
    settle(&checked);
    checked.open_documents(vec![incoming.clone()]);
    assert!(!checked.ui.get_view().confirm_ingress);
    assert!(checked.runtime.borrow().batch.inputs.contains(&incoming));
}

#[test]
fn active_create_projects_current_facts_without_inheriting_preview_metadata() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let outcomes = [
        ("one.eml", Outcome::Ready),
        ("two.eml", Outcome::Failed(ErrorCode::Malformed)),
        ("three.eml", Outcome::NeedsChecking),
    ];
    let check_items = outcomes
        .into_iter()
        .enumerate()
        .map(|(index, (name, outcome))| {
            let mut item = observation(outcome, root.path(), name);
            item.index = index;
            item
        })
        .collect();
    let c = view(check_items, Kind::Check);
    let known: Arc<[eml_core::KnownSource]> = outcomes
        .into_iter()
        .enumerate()
        .map(|(index, (name, _))| eml_core::KnownSource {
            index,
            native: root.path().join(name),
            display: name.into(),
        })
        .collect();
    let handle = ReportHandle(Rc::new(RefCell::new(RunReport {
        start: Some(RunStart {
            known,
            total: 3,
            selected_paths: 3,
            email_count: 3,
            skipped: Default::default(),
            run_error: None,
            output_unavailable: false,
            check: false,
            collection_complete: true,
        }),
        copying: Some(0),
        ..RunReport::default()
    })));
    let mut runtime = c.runtime.borrow_mut();
    let batch = &mut runtime.batch;
    batch.active = Some((Kind::Create, 2));
    batch.create = Some(Slot {
        generation: 2,
        report: Some(handle.clone()),
        completion: None,
        launch_error: false,
        stopped: false,
    });
    let rows = batch.rows();
    assert_eq!(rows[0].status, RowStatus::Copying);
    assert_eq!(rows[1].status, RowStatus::Waiting);
    assert_eq!(rows[2].status, RowStatus::Waiting);

    let mut failed = observation(
        Outcome::Failed(ErrorCode::ReadFailed),
        root.path(),
        "one.eml",
    );
    failed.source_bytes = None;
    failed.copy_bytes = None;
    handle.0.borrow_mut().items.push(failed);
    let rows = batch.rows();
    assert_eq!(rows[0].item.source_bytes, None);
    assert!(rows[0].item.removed.is_empty());

    batch.active = None;
    let slot = batch.create.as_mut().unwrap();
    slot.stopped = true;
    slot.completion = Some(WorkerCompletion {
        state: WorkerState::Stopped,
        failure: None,
        report: handle,
        capture: ReportCapture::Unavailable,
        approval: None,
    });
    let rows = batch.rows();
    assert_eq!(rows[2].status, RowStatus::Settled(Outcome::NotProcessed));
}

#[test]
fn active_projection_work_is_bounded_by_changed_rows() {
    i_slint_backend_testing::init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    for size in [1024, 4096, eml_core::MAX_COLLECTED_ITEMS] {
        let c = crate::DesktopController::new(
            eml_core::run,
            scratch.path().to_owned(),
            crate::preferences::Preferences::load(scratch.path().join("prefs")),
        )
        .unwrap();
        let known: Arc<[eml_core::KnownSource]> = (0..size)
            .map(|index| {
                let path = scratch.path().join(format!("{index}.eml"));
                eml_core::KnownSource {
                    index,
                    native: path.clone(),
                    display: path,
                }
            })
            .collect();
        let handle = ReportHandle::default();
        handle.0.borrow_mut().start = Some(RunStart {
            known,
            total: size,
            selected_paths: size,
            email_count: size,
            check: true,
            collection_complete: true,
            skipped: Default::default(),
            run_error: None,
            output_unavailable: false,
        });
        let (_sender, receiver) = mpsc::channel();
        {
            let mut runtime = c.runtime.borrow_mut();
            runtime.batch.inputs = vec![scratch.path().to_owned()];
            runtime.batch.active = Some((Kind::Check, 1));
            runtime.batch.check = Some(Slot {
                generation: 1,
                report: Some(handle.clone()),
                completion: None,
                launch_error: false,
                stopped: false,
            });
            runtime.active = Some(crate::Active {
                kind: Kind::Check,
                generation: 1,
                stop_at: None,
                estimate: crate::state::ProgressEstimate::start(crate::now_ms()),
                worker: WorkerRun {
                    control: RunControl::default(),
                    stopped: false,
                    receiver,
                    task: None,
                    report: handle.clone(),
                },
            });
        }
        c.refresh();
        assert_eq!(c.model.row_count(), size);
        c.row_projections.set(0);
        let start = std::time::Instant::now();
        for _ in 0..15 {
            c.tick();
        }
        eprintln!("{size} rows, 15 unchanged ticks: {:?}", start.elapsed());
        assert_eq!(c.row_projections.get(), 0);
        let mut item = observation(Outcome::Ready, scratch.path(), "0.eml");
        item.index = 0;
        handle.0.borrow_mut().items.push(item);
        c.tick();
        assert_eq!(c.row_projections.get(), 1);
        assert_eq!(c.model.row_data(0).unwrap().status, "Ready");
        if size == 4096 {
            for index in [1, size - 1] {
                let mut item = observation(
                    Outcome::Failed(ErrorCode::Malformed),
                    scratch.path(),
                    &format!("{index}.eml"),
                );
                item.index = index;
                handle.0.borrow_mut().items.push(item);
            }
            c.tick();
            let listener = Box::pin(ModelChangeListenerContainer::<Observed>::default());
            c.model
                .model_tracker()
                .attach_peer(listener.as_ref().model_peer());
            let ui = c.window();
            let verify = |move_selection: &dyn Fn(), bound| {
                listener.as_ref().get().0.borrow_mut().clear();
                c.row_projections.set(0);
                move_selection();
                assert!(c.row_projections.get() <= bound);
                assert!(
                    listener
                        .as_ref()
                        .get()
                        .0
                        .borrow()
                        .iter()
                        .all(|change| matches!(change, Change::Updated(_)))
                );
            };
            verify(
                &|| ui.invoke_select_email(c.model.row_data(0).unwrap().key),
                1,
            );
            verify(&|| ui.invoke_navigate_email(1, 0), 2);
            assert_eq!(c.selected_original(), Some(scratch.path().join("1.eml")));
            ui.invoke_toggle_problems();
            assert_eq!(c.model.row_count(), 2);
            verify(&|| ui.invoke_navigate_email(0, 1), 2);
            assert_eq!(
                c.selected_original(),
                Some(scratch.path().join(format!("{}.eml", size - 1)))
            );
            verify(&|| ui.invoke_clear_selected(), 1);
            assert!(c.selected_original().is_none());
        }
    }
}

#[test]
fn stopped_report_survives_destination_recovery_until_a_new_create() {
    use crate::{BatchState, DesktopController, preferences::Preferences};
    use eml_core::{GuardedRun, ItemOutcome};
    use std::{
        fs,
        time::{Duration, Instant},
    };

    struct StopAfterCopy<'a>(&'a mut RunSink, &'a RunControl);
    impl EventSink for StopAfterCopy<'_> {
        fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
            if let Event::Item(item) = &event
                && matches!(item.result, ItemOutcome::Created(..))
            {
                self.1.request_stop();
            }
            self.0.emit(event)
        }
    }

    i_slint_backend_testing::init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let sources = root.join("inputs");
    let output = root.join("output");
    let alternate = root.join("alternate");
    let offline = root.join("offline");
    for folder in [&sources, &output, &alternate] {
        fs::create_dir(folder).unwrap();
    }
    let input = include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    let golden = include_bytes!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml");
    for name in ["01.eml", "02.eml"] {
        fs::write(sources.join(name), input).unwrap();
    }
    let c = DesktopController::new_reviewed(root.to_owned(), Preferences::load(root.join("prefs")))
        .unwrap();
    let ui = c.window();
    let settle = || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while c.is_busy() {
            assert!(Instant::now() < deadline);
            c.tick();
            thread::yield_now();
        }
    };
    c.stage(vec![sources]).unwrap();
    c.set_destination(Some(output.clone()));
    settle();

    let approval = c.runtime.borrow().batch.approval().unwrap();
    c.runtime.borrow_mut().batch.remove();
    c.start_pending_with(|request| {
        WorkerRun::spawn(
            request,
            RunControl::default(),
            RunDescriptor {
                kind: RunKind::Create,
                ordinal: 2,
            },
            eml_protocol::MAX_RUN_BYTES,
            move |request, control, sink| {
                let GuardedRun::Executed(execution) = eml_core::run_reviewed(
                    request,
                    &approval,
                    control,
                    &mut StopAfterCopy(sink, control),
                )?
                else {
                    panic!("The first Create must reach real execution");
                };
                let (outcome, approval) = *execution;
                assert_eq!(outcome.published(), 1);
                Ok(NativeResult::Ran(
                    Box::new(outcome),
                    Some(Arc::new(approval)),
                ))
            },
        )
    });
    settle();
    assert_eq!(ui.get_view().state, BatchState::Stopped);
    let stopped = c.capture_export().unwrap();
    c.cancel_export(&stopped);
    assert_eq!(
        fs::read(output.join("inputs/01.attachments-removed.eml")).unwrap(),
        golden
    );
    assert!(!output.join("inputs/02.attachments-removed.eml").exists());

    fs::rename(&output, &offline).unwrap();
    c.start_selection();
    settle();
    assert_eq!(ui.get_view().primary.as_str(), "Check Again");
    assert!(ui.get_view().can_start);
    assert!(ui.get_view().footer_notice.contains("stopped"));
    assert_eq!(
        c.settled_report(),
        Some((stopped.generation, stopped.jsonl.clone()))
    );

    fs::rename(&offline, &output).unwrap();
    for folder in [output, alternate.clone()] {
        c.set_destination(Some(folder));
        assert!(!ui.get_view().can_start);
        c.start_over();
        assert!(ui.get_view().confirm_ingress);
        ui.invoke_cancel_ingress();
        settle();
        assert!(ui.get_view().can_start);
        assert!(ui.get_view().footer_notice.contains("stopped"));
        let (generation, updated) = c.settled_report().unwrap();
        assert!(generation > stopped.generation);
        eml_protocol::records::validate_batch(&updated).unwrap();
        let stopped_runs = stopped
            .jsonl
            .splitn(2, |byte| *byte == b'\n')
            .nth(1)
            .unwrap();
        let updated_runs = updated.splitn(2, |byte| *byte == b'\n').nth(1).unwrap();
        assert!(updated_runs.starts_with(stopped_runs));
    }
    assert_eq!(fs::read_dir(&alternate).unwrap().count(), 0);

    c.start_over();
    assert!(ui.get_view().confirm_ingress);
    ui.invoke_cancel_ingress();
    let exported = root.join("stopped.jsonl");
    let (_, expected) = c.settled_report().unwrap();
    c.start_export(exported.clone());
    settle();
    assert_eq!(fs::read(exported).unwrap().as_slice(), expected.as_ref());

    c.set_destination(Some(alternate.clone()));
    settle();
    assert_eq!(c.unsaved_report_generation(), None);

    c.start_selection();
    settle();
    assert_eq!(ui.get_view().state, BatchState::Done);
    assert!(!ui.get_view().footer_notice.contains("stopped"));
    let (generation, complete) = c.settled_report().unwrap();
    assert!(generation > stopped.generation);
    assert_ne!(complete, stopped.jsonl);
    for name in ["01.attachments-removed.eml", "02.attachments-removed.eml"] {
        assert_eq!(
            fs::read(alternate.join("inputs").join(name)).unwrap(),
            golden
        );
    }
}
