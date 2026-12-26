//! Controller ownership and native feedback contracts.
use super::*;

#[test]
fn rejected_retry_releases_the_previous_create_report() {
    use worker::{ReportCapture, ReportHandle, WorkerCompletion, WorkerState};

    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    let completion = |state, report| WorkerCompletion {
        state,
        failure: None,
        report,
        capture: ReportCapture::Unavailable,
        approval: None,
    };
    {
        let mut runtime = c.runtime.borrow_mut();
        let batch = &mut runtime.batch;
        batch.replace_inputs(vec![root.path().join("sample.eml")]);
        let (kind, generation) = batch.start().unwrap();
        batch.settle(
            kind,
            generation,
            completion(WorkerState::Completed, ReportHandle::default()),
            false,
        );
        batch.remove();
        let (kind, generation) = batch.start().unwrap();
        let prior = ReportHandle::default();
        batch.slot_mut(kind).unwrap().report = Some(prior.clone());
        batch.settle(
            kind,
            generation,
            completion(WorkerState::Stopped, prior),
            true,
        );
        assert_eq!(batch.state(), State::Stopped);
        batch.remove();
    }

    c.start_pending_with(|request| {
        assert_eq!(request.mode, RunMode::Create);
        Err(std::io::Error::other("test launcher refused the worker"))
    });
    let runtime = c.runtime.borrow();
    assert!(runtime.active.is_none());
    assert!(runtime.batch.active.is_none());
    assert!(runtime.batch.previous_create.is_none());
    let slot = runtime.batch.create.as_ref().unwrap();
    assert!(slot.launch_error);
    assert_eq!(
        slot.completion.as_ref().unwrap().state,
        WorkerState::Rejected
    );
}

#[test]
fn output_folder_action_names_the_platform_file_manager() {
    #[cfg(target_os = "macos")]
    assert_eq!(platform::file_manager_label(), "Show in Finder");
    #[cfg(not(target_os = "macos"))]
    assert_eq!(platform::file_manager_label(), "Show in File Manager");
}

#[test]
fn destination_requires_unlocked_controller_and_editable_batch() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    assert_eq!(c.runtime.borrow().batch.state(), State::Empty);
    let unlocked_empty = c.can_destination();
    assert!(!c.can_reset());
    c.runtime
        .borrow_mut()
        .batch
        .inputs
        .push(root.path().join("sample.eml"));
    assert_eq!(c.runtime.borrow().batch.state(), State::Checking);
    let unlocked_checking = c.can_destination();
    assert!(c.can_reset());
    c.runtime.borrow_mut().quit = true;
    let locked_checking = c.can_destination();
    assert!(!c.can_reset());
    assert_eq!(
        (unlocked_empty, unlocked_checking, locked_checking),
        (false, true, false)
    );
}

#[test]
fn reveal_actions_require_an_unlocked_qualified_batch() {
    #[derive(Default)]
    struct ItemCapture(Option<eml_core::SettledItem>);
    impl eml_core::EventSink for ItemCapture {
        fn emit(&mut self, event: eml_core::Event<'_>) -> std::io::Result<()> {
            if let eml_core::Event::Item(item) = event {
                self.0 = Some(item.into());
            }
            Ok(())
        }
    }

    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    let source = root.path().join("mail.eml");
    std::fs::write(
        &source,
        include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
    )
    .unwrap();
    let request = eml_core::RunRequest::from_absolute(
        vec![source],
        eml_core::OutputLocation::BesideSource,
        eml_core::RunMode::Create,
    )
    .unwrap();
    let mut capture = ItemCapture::default();
    eml_core::run(&request, &eml_core::RunControl::default(), &mut capture).unwrap();
    let item = capture.0.unwrap();
    let copy = item.reveal_path().unwrap().to_owned();
    let source = item.source.clone();
    assert!(!c.can_show_original() && !c.can_show_copy() && !c.can_show_output());
    {
        let mut runtime = c.runtime.borrow_mut();
        runtime.batch.inputs.push(source.clone());
        runtime.presentation.select(Some(source.clone()));
    }
    assert!(c.can_show_original());
    assert!(!c.can_show_copy() && !c.can_show_output());
    c.row_locations
        .borrow_mut()
        .insert(source.clone(), (0, Some(0)));
    c.rows.borrow_mut().push(present::Row {
        key: source,
        status: present::RowStatus::Settled(item.outcome()),
        kind: Kind::Create,
        item,
        copy: Some(copy),
        historical: false,
        changed_after_check: false,
    });
    assert!(c.can_show_copy());
    assert!(!c.can_show_output());
    let report = worker::ReportHandle::default();
    c.runtime.borrow_mut().batch.create = Some(state::Slot {
        generation: 1,
        report: Some(report.clone()),
        completion: Some(worker::WorkerCompletion {
            state: worker::WorkerState::Completed,
            failure: None,
            report,
            capture: worker::ReportCapture::Unavailable,
            approval: None,
        }),
        launch_error: false,
        stopped: false,
    });
    assert!(c.can_show_output());
    c.runtime.borrow_mut().quit = true;
    assert!(!c.can_show_original() && !c.can_show_copy() && !c.can_show_output());
    c.runtime.borrow_mut().quit = false;
    c.rows.borrow_mut().clear();
    assert!(!c.can_show_copy() && !c.can_show_output());
}

#[test]
fn owned_save_panel_rejects_stale_epoch_and_locked_controller_independently() {
    i_slint_backend_testing::init_no_event_loop();
    for stale in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let c = DesktopController::new(
            eml_core::run,
            root.path().to_owned(),
            preferences::Preferences::load(root.path().join("settings")),
        )
        .unwrap();
        let source = ReportExport {
            epoch: c.panel_epoch(),
            generation: 0,
            jsonl: Arc::from(b"synthetic report\n".as_slice()),
            token: Rc::new(()),
            decision: None,
        };
        *c.pending_save.borrow_mut() = Some(source.clone());
        if stale {
            c.panel_epoch.set(c.panel_epoch() + 1);
        } else {
            c.runtime.borrow_mut().quit = true;
        }
        assert!(c.owns_export_panel(&source));
        assert_eq!(c.locked(), !stale);
        assert_eq!(source.epoch != c.panel_epoch(), stale);
        let path = root.path().join("refused.jsonl");
        c.start_captured_export(source, path.clone());
        assert!(c.pending_save.borrow().is_none());
        assert!(c.runtime.borrow().export.is_none());
        assert!(!path.exists());
    }
}

#[test]
fn busy_projection_distinguishes_active_check_writer_and_pending_work() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    assert!(!c.is_busy() && !c.runtime.borrow().has_active_work());
    c.runtime.borrow_mut().batch.pending = Some(Kind::Check);
    assert!(c.is_busy());
    assert!(!c.runtime.borrow().has_active_work());
    c.runtime.borrow_mut().batch.pending = None;
    c.runtime.borrow_mut().export = Some(ExportJob {
        decision: None,
        generation: 0,
        path: root.path().join("report.jsonl"),
        task: std::thread::spawn(|| Ok(())),
    });
    assert!(c.is_busy() && c.runtime.borrow().has_active_work());
    c.runtime
        .borrow_mut()
        .export
        .take()
        .unwrap()
        .task
        .join()
        .unwrap()
        .unwrap();
    let mail = root.path().join("mail.eml");
    std::fs::write(&mail, b"Subject: Test\r\n\r\nBody").unwrap();
    c.stage(vec![mail]).unwrap();
    assert!(c.runtime.borrow().active.is_some());
    assert!(c.is_busy() && c.runtime.borrow().has_active_work());
}

#[test]
fn stale_native_opener_feedback_cannot_replace_a_later_batch_notice() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    c.open_advisory(OpenTarget::Main, "stale opener error", move || {
        rx.recv().unwrap();
        Err("failed".into())
    });
    c.stage(vec![root.path().join("next.eml")]).unwrap();
    c.message("current batch notice");
    tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !c.open_jobs.borrow().is_empty() {
        c.tick();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(
        c.notice.borrow().as_ref().unwrap().text(),
        "current batch notice"
    );
}
#[test]
fn quit_waits_for_owned_report_writer_and_invalidates_late_panels() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        rx.recv().unwrap();
        Ok(())
    });
    c.runtime.borrow_mut().export = Some(ExportJob {
        decision: None,
        generation: 0,
        path: root.path().join("report"),
        task,
    });
    c.hover_drop(false);
    assert!(!c.ui.get_drop_hovered());
    c.hover_drop(true);
    assert!(c.ui.get_drop_hovered());
    let epoch = c.panel_epoch();
    assert!(!c.request_quit());
    assert_ne!(epoch, c.panel_epoch());
    assert!(!c.ui.get_drop_hovered());
    c.hover_drop(true);
    assert!(!c.ui.get_drop_hovered());
    c.stop_and_quit();
    c.tick();
    assert!(!c.should_exit());
    tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !c.should_exit() {
        c.tick();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(!c.is_busy());
}

#[test]
fn theme_tokens_keep_readable_contrast_in_both_schemes() {
    use std::collections::BTreeMap;
    fn luminance(rgb: u32) -> f64 {
        let channels = [rgb >> 16, rgb >> 8, rgb];
        channels
            .into_iter()
            .zip([0.2126, 0.7152, 0.0722])
            .map(|(v, weight)| {
                let c = f64::from(v & 255) / 255.0;
                weight
                    * if c <= 0.04045 {
                        c / 12.92
                    } else {
                        ((c + 0.055) / 1.055).powf(2.4)
                    }
            })
            .sum()
    }
    fn ratio(a: u32, b: u32) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    assert_eq!(ratio(0, 0xffffff), 21.0);
    assert_eq!(ratio(0x777777, 0x777777), 1.0);
    let tokens: BTreeMap<_, Vec<_>> = include_str!("../ui/theme.slint")
        .lines()
        .filter(|line| line.contains("<color>"))
        .map(|line| {
            let name = line
                .split('>')
                .nth(1)
                .unwrap()
                .split(':')
                .next()
                .unwrap()
                .trim();
            let colors = line
                .split('#')
                .skip(1)
                .map(|s| u32::from_str_radix(&s[..6], 16).unwrap())
                .collect();
            (name, colors)
        })
        .collect();
    assert_eq!(tokens["on-accent"].len(), 2);
    for (&front, &back) in tokens["on-accent"].iter().zip(&tokens["accent"]) {
        assert!(ratio(front, back) >= 4.5);
    }
    for background in ["surface", "raised", "accent-soft"] {
        for (scheme, (&front, &back)) in tokens["control-border"]
            .iter()
            .zip(&tokens[background])
            .enumerate()
        {
            let contrast = ratio(front, back);
            assert!(
                contrast >= 3.0,
                "Control border on {background}, scheme {scheme}: {contrast}"
            );
        }
        for foreground in ["text", "muted", "accent", "ok", "warn", "bad"] {
            assert_eq!(tokens[foreground].len(), 2);
            assert_eq!(tokens[background].len(), 2);
            for (scheme, (&front, &back)) in tokens[foreground]
                .iter()
                .zip(&tokens[background])
                .enumerate()
            {
                let contrast = ratio(front, back);
                assert!(
                    contrast >= 4.5,
                    "{foreground} on {background}, scheme {scheme}: {contrast}"
                );
            }
        }
    }
}

#[test]
fn native_open_remains_nonblocking_scoped_and_clears_recovered_errors() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    for target in [OpenTarget::About, OpenTarget::Licenses] {
        let (release, wait) = std::sync::mpsc::channel();
        c.open_advisory(target, "Cannot open notices. Try again.", move || {
            wait.recv().unwrap();
            Err("missing fixture".into())
        });
        c.message("A separate operation completed.");
        let notice = match target {
            OpenTarget::About => c.about.get_notice(),
            OpenTarget::Licenses => c.licenses.get_notice(),
            OpenTarget::Main => unreachable!(),
        };
        assert_eq!(notice, "Opening…");
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !c.open_jobs.borrow().is_empty() {
            c.tick();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let (notice, detail) = match target {
            OpenTarget::About => (c.about.get_notice(), c.about.get_notice_details()),
            OpenTarget::Licenses => (c.licenses.get_notice(), c.licenses.get_notice_details()),
            OpenTarget::Main => unreachable!(),
        };
        assert_eq!(notice, "Cannot open notices. Try again.");
        assert_eq!(detail, "missing fixture");
        assert_eq!(c.ui.get_view().notice, "A separate operation completed.");
        c.open_advisory(target, "Cannot open notices. Try again.", || Ok(()));
        while !c.open_jobs.borrow().is_empty() {
            c.tick();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let (notice, detail) = match target {
            OpenTarget::About => (c.about.get_notice(), c.about.get_notice_details()),
            OpenTarget::Licenses => (c.licenses.get_notice(), c.licenses.get_notice_details()),
            OpenTarget::Main => unreachable!(),
        };
        assert_eq!(notice, "Open command sent.");
        assert!(detail.is_empty());
    }
    let (release, wait) = std::sync::mpsc::channel();
    c.open_advisory(OpenTarget::Main, "Cannot reveal.", move || {
        wait.recv().unwrap();
        Err("obsolete error".into())
    });
    c.message("Newer operation.");
    release.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !c.open_jobs.borrow().is_empty() {
        c.tick();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(c.ui.get_view().notice, "Newer operation.");
}

#[test]
fn a_pending_native_open_allows_another_target_but_not_its_own_duplicate() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let deadline = std::time::Duration::from_secs(5);
    c.open_advisory(OpenTarget::About, "Cannot open the website.", move || {
        wait.recv_timeout(deadline)
            .map_err(|error| error.to_string())
    });
    c.open_advisory(OpenTarget::About, "Duplicate open.", || Ok(()));
    c.open_advisory(OpenTarget::Licenses, "Cannot open the notices.", || Ok(()));
    assert_eq!(c.open_jobs.borrow().len(), 2);

    let ready_by = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !c.open_jobs.borrow()[1].task.is_finished() {
        assert!(std::time::Instant::now() < ready_by);
        std::thread::yield_now();
    }
    c.poll_open_jobs();
    let jobs = c.open_jobs.borrow();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].target == OpenTarget::About);
    assert_eq!(c.about.get_notice(), "Opening…");
    assert_eq!(c.licenses.get_notice(), "Open command sent.");
    release.send(()).unwrap();
}

#[test]
fn an_unnamed_attachment_keeps_its_media_hint() {
    let part = eml_core::RemovedPart {
        section: "2".into(),
        content_type: "image/png".into(),
        filename: None,
        bytes: 100,
        decoded_bytes: None,
        sha256_decoded: None,
        reason: eml_core::RemovalReason::Attachment,
    };
    let view = wording::attachment(&part);
    assert_eq!(view.name, "Attachment");
    assert_eq!(view.kind, "image/png");
    assert_eq!(view.size, "100 B");
}

#[path = "../tests/desktop/polish_state.rs"]
mod polish_state;

#[test]
fn request_rejection_wording_preserves_the_actual_cause() {
    let error = eml_core::RequestPathError::AbsoluteSelectionRequired;
    assert_eq!(crate::wording::request_error(&error), error.to_string());
    let error = eml_core::RequestPathError::InvalidPath {
        path: eml_core::RequestPath::Input(0),
        violation: eml_core::PathViolation::EmbeddedNul,
    };
    assert!(crate::wording::request_error(&error).contains("NUL"));
    assert!(!crate::wording::request_error(&error).contains("Too many items"));
}

#[cfg(unix)]
#[test]
fn invalid_destination_keeps_the_choice_and_renders_the_core_path_cause() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    {
        let mut runtime = c.runtime.borrow_mut();
        runtime.batch.inputs.push(root.path().join("selected.eml"));
        runtime.batch.pending = Some(Kind::Check);
    }
    c.set_destination(Some(PathBuf::from(OsString::from_vec(
        b"/invalid\0folder".to_vec(),
    ))));
    assert!(c.runtime.borrow().batch.destination.is_none());
    let expected = eml_core::RequestPathError::InvalidPath {
        path: eml_core::RequestPath::OutputDirectory,
        violation: eml_core::PathViolation::EmbeddedNul,
    }
    .to_string();
    assert_eq!(c.notice.borrow().as_ref().unwrap().text(), expected);
}

#[test]
fn quit_now_still_waits_for_the_owned_report_writer() {
    use i_slint_backend_testing::mock_elapsed_time;
    use std::{
        sync::{Mutex, mpsc},
        time::{Duration, Instant},
    };
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("mail.eml");
    std::fs::write(
        &input,
        include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
    )
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let c = DesktopController::new(
        move |r, control, sink| {
            if r.mode == RunMode::Create {
                rx.lock().unwrap().recv().unwrap();
            }
            eml_core::run(r, control, sink)
        },
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    c.stage(vec![input]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while c.is_busy() {
        c.tick();
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    c.start_selection();
    let (write_tx, write_rx) = mpsc::channel();
    let task = std::thread::spawn(move || {
        write_rx.recv().unwrap();
        Ok(())
    });
    c.runtime.borrow_mut().export = Some(ExportJob {
        decision: None,
        generation: 0,
        path: root.path().join("report.jsonl"),
        task,
    });
    c.request_quit();
    c.stop_and_quit();
    mock_elapsed_time(Duration::from_secs(5));
    c.tick();
    c.quit_now();
    assert!(!c.should_exit());
    assert!(c.runtime.borrow().active.is_some());
    write_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !c.should_exit() {
        c.tick();
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(c.runtime.borrow().active.is_some());
    tx.send(()).unwrap();
}

#[test]
fn displaying_the_saved_report_text_does_not_enable_reveal() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = DesktopController::new(
        eml_core::run,
        root.path().to_owned(),
        preferences::Preferences::load(root.path().join("settings")),
    )
    .unwrap();
    *c.saved_report.borrow_mut() = Some(SavedReport {
        path: root.path().join("saved.jsonl"),
        generation: 0,
    });
    c.message(eml_core::catalog::REPORT_SAVED);
    assert!(!c.can_show_report());
    c.set_notice(Notice::ReportSaved);
    assert!(c.can_show_report());
    assert!(!c.can_show_copy());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(5_999));
    c.tick();
    assert!(c.can_show_report());
    assert_eq!(c.ui.get_view().notice, eml_core::catalog::REPORT_SAVED);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1));
    assert!(c.can_show_report());
    c.dismiss_notice();
    assert!(c.ui.get_view().notice.is_empty());
    c.tick();
    assert!(c.notice.borrow().is_none());
    assert!(!c.can_show_report());
    c.set_notice(Notice::ReportSaved);
    c.runtime.borrow_mut().quit = true;
    assert!(!c.can_show_report());
}
