//! Deterministic late export completion at the controller boundary.
use super::*;
use crate::worker::{ReportCapture, ReportHandle, WorkerCompletion};

#[test]
fn older_export_finishes_without_accepting_ingress_for_a_new_report() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    let wait = |condition: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !condition() {
            assert!(std::time::Instant::now() < deadline);
            c.tick();
            std::thread::yield_now();
        }
    };
    let mail = root.path().join("old.eml");
    std::fs::write(
        &mail,
        include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
    )
    .unwrap();
    c.stage(vec![mail]).unwrap();
    wait(&|| !c.is_busy());
    let (generation, source) = c.settled_report().unwrap();
    let path = root.path().join("check.jsonl");
    let target = path.clone();
    let (release, blocked) = std::sync::mpsc::channel();
    c.runtime.borrow_mut().export = Some(ExportJob {
        generation,
        decision: None,
        path: path.clone(),
        task: std::thread::spawn(move || {
            blocked.recv().unwrap();
            export_report(&target, &source)
        }),
    });
    c.start_selection();
    wait(&|| c.runtime.borrow().batch.state() == State::Done);
    let new = root.path().join("incoming.eml");
    std::fs::write(&new, b"Subject: New\r\n\r\nBody").unwrap();
    c.open_documents(vec![new]);
    assert!(c.ui.get_view().confirm_ingress);
    release.send(()).unwrap();
    wait(&|| c.runtime.borrow().export.is_none());
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .contains("\"dry_run\":true")
    );
    assert!(c.ui.get_view().confirm_ingress);
    assert_eq!(c.runtime.borrow().batch.state(), State::Done);
    assert!(c.unsaved_report_generation().is_some());
}

#[test]
fn a_continue_rejection_keeps_the_stopped_capture_during_a_new_check() {
    i_slint_backend_testing::init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let c = DesktopController::new_reviewed(
        root.to_owned(),
        preferences::Preferences::load(root.join("settings")),
    )
    .unwrap();
    let stopped: Arc<[u8]> = Arc::from(b"stopped create capture\n".as_slice());
    let generation = {
        let mut runtime = c.runtime.borrow_mut();
        let batch = &mut runtime.batch;
        batch.replace_inputs(vec![root.join("mail.eml")]);
        let (kind, generation) = batch.start().unwrap();
        let completion = |state, capture| WorkerCompletion {
            state,
            failure: None,
            report: ReportHandle::default(),
            capture,
            approval: None,
        };
        batch.settle(
            kind,
            generation,
            completion(WorkerState::Completed, ReportCapture::Unavailable),
            false,
        );
        batch.remove();
        let (kind, stopped_generation) = batch.start().unwrap();
        batch.settle(
            kind,
            stopped_generation,
            completion(
                WorkerState::Stopped,
                ReportCapture::Complete(stopped.clone()),
            ),
            true,
        );
        batch.remove();
        let (kind, retry) = batch.start().unwrap();
        let failure = eml_core::InvalidRequest::OutputDirectory {
            path: root.join("offline"),
            error: io::ErrorKind::NotFound.into(),
            link: false,
        }
        .into_failure();
        batch.settle(kind, retry, WorkerCompletion::rejected(failure), false);
        assert!(batch.review_changed && batch.approval().is_none());
        assert_eq!(batch.start().unwrap().0, Kind::Check);
        stopped_generation
    };
    assert_eq!(c.settled_report(), Some((generation, stopped)));
}
