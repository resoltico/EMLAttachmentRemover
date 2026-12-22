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

#[test]
fn exportable_check_is_protected_during_save_folder_recovery() {
    i_slint_backend_testing::init_no_event_loop();
    for variant in ["reset", "ingress", "recent"] {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path();
        let output = root.join("output");
        let former = root.join("former");
        std::fs::create_dir(&output).unwrap();
        std::fs::create_dir(&former).unwrap();
        let mail = root.join("mail.eml");
        let fixture =
            include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
        std::fs::write(&mail, fixture).unwrap();
        let mut prefs = preferences::Preferences::load(root.join("settings"));
        prefs.set_destination(Some(former.clone())).unwrap();
        prefs.set_destination(Some(output.clone())).unwrap();
        let c = DesktopController::new_reviewed(root.to_owned(), prefs).unwrap();
        let wait = |condition: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while !condition() {
                assert!(std::time::Instant::now() < deadline);
                c.tick();
                std::thread::yield_now();
            }
        };
        c.stage(vec![mail]).unwrap();
        wait(&|| !c.is_busy());
        let pinned = c.settled_report().unwrap();
        std::fs::rename(&output, root.join("offline")).unwrap();
        std::fs::remove_dir(&former).unwrap();
        std::fs::write(&former, b"sentinel").unwrap();
        c.start_selection();
        wait(&|| c.ui.get_view().state == BatchState::Checking && c.can_save_report());
        assert_eq!(c.settled_report(), Some(pinned.clone()));

        match variant {
            "reset" => {
                c.start_over();
                assert!(c.ui.get_view().confirm_ingress);
                wait(&|| !c.is_busy());
                let newer = c.settled_report().unwrap().0;
                assert!(newer > pinned.0);
                assert!(
                    c.ui.get_view()
                        .decision_body
                        .contains(&format!("run {newer}"))
                );
                assert!(!c.ui.get_view().can_export);
                c.ui.invoke_accept_ingress();
                assert!(c.ui.get_view().confirm_ingress);
                assert_eq!(c.ui.get_view().state, BatchState::Ready);
                assert_eq!(c.ui.get_view().decision_action, "Discard Report");
                assert!(c.ui.get_view().can_export);
                c.ui.invoke_accept_ingress();
                assert_eq!(c.ui.get_view().state, BatchState::Empty);
            }
            "ingress" => {
                let added = root.join("added.eml");
                std::fs::write(&added, fixture).unwrap();
                c.open_documents(vec![added.clone()]);
                assert!(c.ui.get_view().confirm_ingress);
                let panel = c.capture_export().unwrap();
                assert_eq!(panel.generation, pinned.0);

                let (release, blocked) = std::sync::mpsc::channel();
                let path = root.join("first.jsonl");
                let target = path.clone();
                c.pending_save.borrow_mut().take();
                c.runtime.borrow_mut().export = Some(ExportJob {
                    path,
                    generation: panel.generation,
                    decision: panel.decision,
                    task: std::thread::spawn(move || {
                        blocked.recv().unwrap();
                        export_report(&target, &panel.jsonl)
                    }),
                });
                wait(&|| c.runtime.borrow().active.is_none());
                let newer = c.settled_report().unwrap();
                assert!(newer.0 > pinned.0);
                release.send(()).unwrap();
                wait(&|| !c.is_busy());
                assert_eq!(
                    std::fs::read(root.join("first.jsonl")).unwrap().as_slice(),
                    pinned.1.as_ref()
                );
                assert!(c.ui.get_view().confirm_ingress);
                assert!(!c.runtime.borrow().batch.inputs.contains(&added));

                c.ui.invoke_accept_ingress();
                let path = root.join("current.jsonl");
                c.start_export(path.clone());
                wait(&|| !c.is_busy());
                assert_eq!(std::fs::read(path).unwrap().as_slice(), newer.1.as_ref());
                assert!(c.runtime.borrow().batch.inputs.contains(&added));
            }
            "recent" => {
                let former_key =
                    c.ui.get_recent_destinations()
                        .iter()
                        .find(|row| row.key == row_key(&former))
                        .unwrap()
                        .key;
                c.ui.invoke_recent_destination(former_key);
                wait(&|| !c.is_busy());
                assert!(!c.ui.get_view().can_start);
                assert!(c.ui.get_view().banner.contains("isn’t a folder"));
                assert!(c.ui.get_view().footer_notice.contains("previous Check"));
                assert_eq!(std::fs::read(former).unwrap(), b"sentinel");
                assert_eq!(c.settled_report(), Some(pinned.clone()));
                let path = root.join("retained.jsonl");
                c.start_export(path.clone());
                wait(&|| !c.is_busy());
                assert_eq!(std::fs::read(path).unwrap().as_slice(), pinned.1.as_ref());
            }
            _ => unreachable!(),
        }
    }
}
