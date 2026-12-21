//! Deterministic late export completion at the controller boundary.
use super::*;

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
    assert!(c.has_unsaved_report());
}
