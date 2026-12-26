//! Core-backed rendering, actions, lifecycle and retained layout requirements.
use super::*;
use eml_gui::{BatchState, MainWindow, Palette};
use i_slint_backend_testing::{ElementHandle, ElementRoot};
use slint::Model;

fn labels(ui: &MainWindow) -> Vec<String> {
    ui.root_element()
        .query_descendants()
        .find_all()
        .iter()
        .filter_map(|e| e.accessible_label().map(|s| s.to_string()))
        .collect()
}

fn label(ui: &MainWindow, text: &str) -> ElementHandle {
    ui.root_element()
        .query_descendants()
        .match_accessible_label(text)
        .find_first()
        .unwrap_or_else(|| panic!("Missing element: {text}; {:?}", labels(ui)))
}

fn inside(element: &ElementHandle, width: f32, height: f32) {
    let p = element.absolute_position();
    let s = element.size();
    assert!(
        p.x >= -0.1
            && p.y >= -0.1
            && p.x + s.width <= width + 0.1
            && p.y + s.height <= height + 0.1,
        "Outside {width}x{height}: {:?} {:?}, {:?}",
        element.accessible_label(),
        p,
        s
    );
}

fn assert_two_complete_rows(ui: &MainWindow) -> ElementHandle {
    let list = ElementHandle::find_by_accessible_label(ui, "Emails")
        .find(|element| {
            element.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::List)
        })
        .unwrap();
    let viewport = list
        .query_descendants()
        .match_type_name("Flickable")
        .find_first()
        .unwrap();
    let origin = viewport.absolute_position();
    let size = viewport.size();
    let mut rows: Vec<_> = list
        .query_descendants()
        .find_all()
        .into_iter()
        .filter(|element| {
            element.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::ListItem)
        })
        .map(|element| (element.absolute_position(), element.size()))
        .collect();
    rows.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
    let complete: Vec<_> = rows
        .iter()
        .filter(|(position, row_size)| {
            position.x >= origin.x - 0.1
                && position.y >= origin.y - 0.1
                && position.x + row_size.width <= origin.x + size.width + 0.1
                && position.y + row_size.height <= origin.y + size.height + 0.1
        })
        .collect();
    eprintln!(
        "S13 rows: outer={:?}; viewport={origin:?} {size:?}; row bounds={rows:?}; complete={}",
        list.size(),
        complete.len()
    );
    assert!(
        complete.len() >= 2,
        "Two complete rows must fit: viewport={origin:?} {size:?}, rows={rows:?}"
    );
    let expected_height = 44.0;
    for (_, row_size) in &complete {
        assert!(
            (row_size.height - expected_height).abs() <= 0.1,
            "Declared fixed row height: {row_size:?}, expected {expected_height}"
        );
    }
    for pair in complete.windows(2) {
        assert!(
            pair[0].0.y + pair[0].1.height <= pair[1].0.y + 0.1,
            "Visible rows overlap: {pair:?}"
        );
    }
    list
}

fn capture(ui: &MainWindow, directory: &Path, name: &str) {
    use std::io::Write;
    mock_elapsed_time(Duration::from_millis(1));
    let pixels = ui.window().take_snapshot().unwrap();
    let mut file =
        std::io::BufWriter::new(fs::File::create(directory.join(format!("{name}.ppm"))).unwrap());
    writeln!(file, "P6\n{} {}\n255", pixels.width(), pixels.height()).unwrap();
    for pixel in pixels.as_slice() {
        file.write_all(&[pixel.r, pixel.g, pixel.b]).unwrap();
    }
}

fn key(ui: &MainWindow, key: impl Into<slint::SharedString>) {
    let text = key.into();
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
    mock_elapsed_time(Duration::from_millis(1));
}

fn shortcut(ui: &MainWindow, key_text: impl Into<slint::SharedString>) {
    let control: slint::SharedString = slint::platform::Key::Control.into();
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed {
            text: control.clone(),
        });
    key(ui, key_text);
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::KeyReleased { text: control });
}

fn test_clipboard(window: &slint::Window) -> Option<String> {
    i_slint_core::window::WindowInner::from_pub(window)
        .context()
        .platform()
        .clipboard_text(slint::platform::Clipboard::DefaultClipboard)
}

fn text_shortcut(window: &slint::Window, text: &str) {
    use slint::platform::{Key, WindowEvent};
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    window.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    mock_elapsed_time(Duration::from_millis(1));
}

fn text_element(window: &impl ElementRoot, name: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(window, name)
        .next()
        .unwrap_or_else(|| panic!("Missing text target: {name}"))
}

fn honor_window_minimum(window: &slint::Window) {
    let component = i_slint_core::window::WindowInner::from_pub(window)
        .try_component()
        .unwrap();
    let component = i_slint_core::item_tree::ItemTreeRc::borrow_pin(&component);
    let h = component
        .as_ref()
        .layout_info(i_slint_core::layout::Orientation::Horizontal);
    let v = component
        .as_ref()
        .layout_info(i_slint_core::layout::Orientation::Vertical);
    let size = window.size().to_logical(window.scale_factor());
    window.set_size(slint::LogicalSize::new(
        size.width.max(h.min),
        size.height.max(v.min),
    ));
}

fn focus_text(window: &impl ElementRoot, name: &str, start: i32, end: i32) {
    let editor = text_element(window, name);
    editor.mock_single_click(slint::platform::PointerEventButton::Left);
    editor.set_accessible_selection_offsets(start, end);
    mock_elapsed_time(Duration::from_millis(1));
}

fn select_first(c: &DesktopController) {
    let row = c.window().get_rows().row_data(0).unwrap();
    if !row.selected {
        c.window().invoke_select_email(row.key);
    }
}

#[test]
fn native_resize_constraints_admit_the_declared_minimum_and_large_windows() {
    use i_slint_core::{item_tree::ItemTreeRc, layout::Orientation, window::WindowInner};
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    for name in ["one.eml", "two.eml", "three.eml"] {
        write(root.path(), name, ATTACHMENT);
    }
    let c = controller(root.path(), eml_core::run);
    let ui = c.window();
    for phase in 0..3 {
        if phase == 1 {
            c.stage(vec![root.path().to_owned()]).unwrap();
            pump(&c, || !c.is_busy());
        } else if phase == 2 {
            c.start_selection();
            pump(&c, || !c.is_busy());
        }
        mock_elapsed_time(Duration::from_millis(1));
        let tree = WindowInner::from_pub(ui.window()).component();
        let component = ItemTreeRc::borrow_pin(&tree);
        for (axis, minimum) in [
            (Orientation::Horizontal, 760.0),
            (Orientation::Vertical, 520.0),
        ] {
            let info = component.as_ref().layout_info(axis);
            assert!(
                info.min <= minimum && info.max >= 4000.0,
                "phase={phase}, {axis:?}: {info:?}"
            );
        }
    }
}

#[test]
fn admission_notice_persists_until_dismissed() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = controller(root.path(), eml_core::run);
    c.open_documents(
        (0..=eml_core::MAX_COLLECTED_ITEMS)
            .map(|n| root.path().join(format!("{n}.eml")))
            .collect(),
    );
    c.tick();
    let text = "Selection too large. More than 32,768 emails. Process the folder in parts.";
    assert!(labels(&c.window()).iter().any(|label| label == text));
    mock_elapsed_time(Duration::from_secs(6));
    c.tick();
    assert_eq!(c.window().get_view().notice.as_str(), text);
    c.window().invoke_dismiss_notice();
    assert!(c.window().get_view().notice.is_empty());
    assert!(!labels(&c.window()).iter().any(|label| label == text));
}

#[test]
fn standard_copy_uses_diagnostic_selection_and_explicit_copy_details_keeps_full_facts() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml"]);
    select_first(&c);
    let ui = c.window();
    let facts = c.clipboard_text().unwrap();
    let weak = Rc::downgrade(&c);
    ui.on_copy_details(move || {
        let c = weak.upgrade().unwrap();
        let text = c.clipboard_text().unwrap();
        i_slint_core::window::WindowInner::from_pub(c.window().window())
            .context()
            .platform()
            .set_clipboard_text(&text, slint::platform::Clipboard::DefaultClipboard);
    });
    let mut view = ui.get_view();
    view.diagnostics = "Code: EXAMPLE
Phase: prepare"
        .into();
    view.diagnostic_summary = "diagnostic selection and more".into();
    ui.set_view(view);
    mock_elapsed_time(Duration::from_millis(1));
    label(&ui, "Details…").mock_single_click(slint::platform::PointerEventButton::Left);
    focus_text(&ui, "Processing details", 0, 10);
    text_shortcut(ui.window(), "c");
    assert_eq!(test_clipboard(ui.window()).as_deref(), Some("diagnostic"));
    label(&ui, "Copy Details").mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(test_clipboard(ui.window()).as_deref(), Some(facts.as_str()));
    text_shortcut(ui.window(), "c");
    assert_eq!(test_clipboard(ui.window()).as_deref(), Some(facts.as_str()));
}

#[test]
fn standard_copy_is_enabled_for_a_focused_diagnostic_without_a_selected_email() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml"]);
    let ui = c.window();
    assert!(c.selected_original().is_none());
    assert!(!ui.get_view().can_copy);
    let mut view = ui.get_view();
    view.diagnostics = "Code: EXAMPLE".into();
    view.diagnostic_summary = "selection without a row".into();
    ui.set_view(view);
    mock_elapsed_time(Duration::from_millis(1));
    label(&ui, "Details…").mock_single_click(slint::platform::PointerEventButton::Left);
    focus_text(&ui, "Processing details", 0, 9);
    text_shortcut(ui.window(), "c");
    assert_eq!(test_clipboard(ui.window()).as_deref(), Some("selection"));
    label(&ui, "Hide details").mock_single_click(slint::platform::PointerEventButton::Left);
    i_slint_core::window::WindowInner::from_pub(ui.window())
        .context()
        .platform()
        .set_clipboard_text(
            "closed editor",
            slint::platform::Clipboard::DefaultClipboard,
        );
    text_shortcut(ui.window(), "c");
    assert_eq!(
        test_clipboard(ui.window()).as_deref(),
        Some("closed editor")
    );
}

#[test]
fn secondary_about_and_license_details_support_copy_and_select_all() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = controller(root.path(), eml_core::run);
    let about = c.about_window();
    about.set_notice("Failed to open website".into());
    about.set_notice_details("about diagnostic selection".into());
    about.show().unwrap();
    text_element(&about, "Details…").mock_single_click(slint::platform::PointerEventButton::Left);
    honor_window_minimum(about.window());
    assert!(
        text_element(&about, "Website opening details")
            .size()
            .height
            >= 100.
    );
    focus_text(&about, eml_core::product::DISPLAY_NAME, 0, 3);
    text_shortcut(about.window(), "c");
    assert_eq!(test_clipboard(about.window()).as_deref(), Some("EML"));
    focus_text(&about, "Website opening details", 0, 5);
    text_shortcut(about.window(), "c");
    assert_eq!(test_clipboard(about.window()).as_deref(), Some("about"));
    text_shortcut(about.window(), "a");
    text_shortcut(about.window(), "c");
    assert_eq!(
        test_clipboard(about.window()).as_deref(),
        Some("about diagnostic selection")
    );
    let licenses = c.license_window();
    licenses.set_licenses("main license terms".into());
    licenses.set_notice("Failed to show notices".into());
    licenses.set_notice_details("license diagnostic selection".into());
    licenses.show().unwrap();
    text_element(&licenses, "Details…")
        .mock_single_click(slint::platform::PointerEventButton::Left);
    focus_text(&licenses, "Software and artwork license terms", 0, 4);
    text_shortcut(licenses.window(), "c");
    assert_eq!(test_clipboard(licenses.window()).as_deref(), Some("main"));
    focus_text(&licenses, "Notices opening details", 0, 7);
    text_shortcut(licenses.window(), "c");
    assert_eq!(
        test_clipboard(licenses.window()).as_deref(),
        Some("license")
    );
    text_shortcut(licenses.window(), "a");
    text_shortcut(licenses.window(), "c");
    assert_eq!(
        test_clipboard(licenses.window()).as_deref(),
        Some("license diagnostic selection")
    );
}

#[test]
fn shared_outcome_explanations_avoid_implementation_terms() {
    use eml_core::catalog::{Consequence::*, *};
    let mut texts: Vec<_> = [
        DestinationQualificationDeferred,
        Published,
        PublicationUnknown,
        NoPublication,
        ExistingUnqualified,
        AddressUnqualified,
        DurabilityUnqualified,
        ResidualCleanup,
        UnknownCleanup,
        CleanupCompletedWithError,
    ]
    .into_iter()
    .map(|c| c.text())
    .collect();
    texts.extend(retention_notices(eml_core::Retention {
        possible_resources: 1,
        ..Default::default()
    }));
    texts.extend(
        [
            Outcome::Ready,
            Outcome::NoChange,
            Outcome::CopySaved,
            Outcome::AlreadyExists,
            Outcome::WillVerify,
            Outcome::NeedsChecking,
            Outcome::Unknown,
            Outcome::NotProcessed,
        ]
        .into_iter()
        .map(|o| o.explanation()),
    );
    texts.extend(
        eml_core::ErrorCode::ALL
            .iter()
            .map(|c| Outcome::Failed(*c).explanation()),
    );
    for text in texts {
        assert!(
            !["publish", "qualif", "namespace", "owned", "prepared"]
                .iter()
                .any(|word| text.to_lowercase().contains(word)),
            "{text}"
        );
    }
}

#[test]
fn detail_actions_share_title_line() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(
        root.path(),
        &["one.eml", "two.eml", "three.eml", "four.eml", "five.eml"],
    );
    let ui = c.window();
    ui.window().set_size(slint::LogicalSize::new(1080., 700.));
    ui.invoke_select_email(
        ui.get_rows()
            .iter()
            .find(|r| r.name == "one.eml")
            .unwrap()
            .key,
    );
    mock_elapsed_time(Duration::from_millis(1));
    let mut detail = ui.get_detail();
    let part = detail.parts.row_data(0).unwrap();
    let mut heights = Vec::new();
    for count in [0, 1, 5] {
        detail.parts = Rc::new(slint::VecModel::from(vec![part.clone(); count])).into();
        ui.set_detail(detail.clone());
        mock_elapsed_time(Duration::from_millis(1));
        let name = label(&ui, "one.eml");
        for action in ["Show Copy", "Show Original", "Copy Details"] {
            assert!(
                (name.absolute_position().y - label(&ui, action).absolute_position().y).abs() <= 1.,
                "{action} is not beside the name"
            );
        }
        let viewport = label(&ui, "Emails")
            .query_descendants()
            .match_type_name("Flickable")
            .find_first()
            .unwrap();
        heights.push(viewport.size().height);
    }
    assert!(
        heights.iter().all(|h| (h - heights[0]).abs() <= 1.),
        "{heights:?}"
    );
    ui.window().set_size(slint::LogicalSize::new(760., 520.));
    mock_elapsed_time(Duration::from_millis(1));
    let list = label(&ui, "Emails");
    let viewport = list
        .query_descendants()
        .match_type_name("Flickable")
        .find_first()
        .unwrap();
    let top = viewport.absolute_position().y;
    let bottom = top + viewport.size().height;
    let complete = list
        .query_descendants()
        .find_all()
        .into_iter()
        .filter(|e| {
            e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::ListItem)
                && e.absolute_position().y >= top - 0.1
                && e.absolute_position().y + e.size().height <= bottom + 0.1
        })
        .count();
    assert!(
        complete >= 3,
        "Only {complete} complete rows in {:?}",
        viewport.size()
    );
}

#[test]
fn status_header_aligns_with_text() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml"]);
    let ui = c.window();
    mock_elapsed_time(Duration::from_millis(1));
    for (heading, text) in [
        ("Email", "one"),
        ("Attachments", "report.pdf"),
        ("Size", "1.0 kB → 834 B"),
        ("Status", "Copy saved"),
    ] {
        let header = label(&ui, heading);
        let cell = label(&ui, text);
        assert!(
            (header.absolute_position().x - cell.absolute_position().x).abs() <= 1.,
            "{heading}: header={:?}, cell={:?}",
            header.absolute_position(),
            cell.absolute_position()
        );
    }
}

pub(super) fn gate(root: &Path) -> (Rc<DesktopController>, Release) {
    write(root, "one.eml", ATTACHMENT);
    write(root, "two.eml", PLAIN);
    write(root, "three.eml", b"");
    let (release, held) = latch();
    let c = controller(root, move |r, control, sink| {
        run_with(r, control, sink, |event, target| {
            let start = r.mode == RunMode::Create && matches!(event, Event::Start(_));
            target.emit(event)?;
            if start {
                held.wait();
            }
            Ok(())
        })
    });
    c.stage(vec![root.to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || {
        c.window()
            .get_view()
            .progress_text
            .starts_with("0 of 3 done")
    });
    (c, release)
}
#[test]
fn real_core_rows_and_headlines_for_check_done_and_rerun() {
    use eml_core::{SettledItem, catalog::HeadlineMode};
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "one.eml", ATTACHMENT);
    write(root.path(), "plain.eml", PLAIN);
    write(root.path(), "invalid.eml", b"");
    let observations = Arc::new(Mutex::new(Vec::new()));
    let runs = observations.clone();
    let c = controller(root.path(), move |r, control, sink| {
        let mut items = Vec::new();
        let outcome = run_with(r, control, sink, |e, t| {
            if let Event::Item(i) = &e {
                items.push(SettledItem::from(*i));
            }
            t.emit(e)
        })?;
        runs.lock().unwrap().push((r.mode, items, outcome.clone()));
        Ok(outcome)
    });
    for _ in 0..2 {
        c.stage(vec![root.path().to_owned()]).unwrap();
        pump(&c, || !c.is_busy());
        for create in [false, true] {
            if create {
                c.start_selection();
                pump(&c, || !c.is_busy());
            }
            let runs = observations.lock().unwrap();
            let (mode, items, outcome) = runs.last().unwrap();
            let mut h = if *mode == RunMode::Check {
                outcome.totals().check_headline(Some(outcome.total()), None)
            } else {
                outcome.totals().headline(HeadlineMode::Done {
                    incomplete_create: false,
                })
            };
            assert_eq!(c.window().get_view().title, h.verdict);
            assert_eq!(
                c.window().get_view().problem,
                h.take_problem().unwrap_or_default()
            );
            let expected: Vec<_> = if *mode == RunMode::Check {
                outcome.totals().plans.labels().collect()
            } else {
                h.parts
            };
            let actual = c.window().get_view().summary;
            assert!(actual.starts_with(&expected.join(" · ")), "{actual}");
            assert_eq!(c.window().get_rows().row_count(), items.len());
            for item in items {
                let name = eml_core::display::DisplayPath::new(Path::new(
                    item.source.file_name().unwrap(),
                ))
                .to_string();
                let row = c
                    .window()
                    .get_rows()
                    .iter()
                    .find(|r| r.name == name)
                    .unwrap();
                assert_eq!(
                    row.status,
                    item.outcome().short_label_for(item.failure.as_ref())
                );
            }
        }
    }
}
#[test]
fn all_existing_has_no_repeated_part() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml", "two.eml"]);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().title, "Finished");
    assert_eq!(
        c.window().get_view().summary,
        "2 already existed · 2 existing copies skipped"
    );
}
#[test]
fn adding_an_email_starts_exactly_one_read_only_request() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let file = write(root.path(), "source.eml", ATTACHMENT);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let called = calls.clone();
    let c = controller(root.path(), move |r, control, sink| {
        called.lock().unwrap().push(r.clone());
        eml_core::run(r, control, sink)
    });
    c.stage(vec![file]).unwrap();
    pump(&c, || !c.is_busy());
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].mode, RunMode::Check);
    assert_eq!(calls[0].output, eml_core::OutputLocation::BesideSource);
    assert!(!root.path().join("source.attachments-removed.eml").exists());
}
#[test]
fn changes_cancel_a_check_and_coalesce_pending_work_without_blocking_create() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let first = write(root.path(), "first.eml", ATTACHMENT);
    let second = write(root.path(), "second.eml", ATTACHMENT);
    let third = write(root.path(), "third.eml", ATTACHMENT);
    let (release, held) = latch();
    use std::sync::atomic::{AtomicUsize, Ordering};
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let running = active.clone();
    let maximum = peak.clone();
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = started.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let called = calls.clone();
    let c = controller(root.path(), move |r, control, sink| {
        let concurrent = running.fetch_add(1, Ordering::SeqCst) + 1;
        maximum.fetch_max(concurrent, Ordering::SeqCst);
        called.lock().unwrap().push(r.clone());
        if r.paths.len() == 1 && r.mode == RunMode::Check {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            held.wait();
        }
        let result = eml_core::run(r, control, sink);
        running.fetch_sub(1, Ordering::SeqCst);
        result
    });
    c.stage(vec![first]).unwrap();
    pump(&c, || started.load(std::sync::atomic::Ordering::SeqCst));
    c.stage(vec![second]).unwrap();
    c.stage(vec![third]).unwrap();
    c.tick();
    assert_eq!(calls.lock().unwrap().len(), 1);
    c.start_selection();
    pump(&c, || c.window().get_view().state == BatchState::Done);
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(calls.lock().unwrap()[1].mode, RunMode::Create);
    assert_eq!(calls.lock().unwrap()[1].paths.len(), 3);
    assert_eq!(peak.load(Ordering::SeqCst), 2);
    assert_eq!(active.load(Ordering::SeqCst), 1);
    release.release();
    pump(&c, || !c.is_busy() && active.load(Ordering::SeqCst) == 0);
    assert_eq!(c.window().get_view().title, "Finished");
}
#[test]
fn obsolete_check_late_results_are_ignored() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let old = write(root.path(), "old.eml", ATTACHMENT);
    let current = write(root.path(), "current.eml", PLAIN);
    let (release, held) = latch();
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = entered.clone();
    let c = controller(root.path(), move |r, control, sink| {
        if r.paths.iter().any(|p| p.ends_with("old.eml")) {
            signal.store(true, std::sync::atomic::Ordering::SeqCst);
            held.wait();
            // Model a read-only call returning late despite cancellation.
            eml_core::run(r, &RunControl::default(), sink)
        } else {
            eml_core::run(r, control, sink)
        }
    });
    c.stage(vec![old]).unwrap();
    pump(&c, || entered.load(std::sync::atomic::Ordering::SeqCst));
    c.start_over();
    c.window().invoke_accept_ingress();
    c.stage(vec![current]).unwrap();
    release.release();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 1);
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().name,
        "current.eml"
    );
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().status,
        "Nothing to remove"
    );
}
#[test]
fn remove_during_check_keeps_the_native_request() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = write(root.path(), "mail.eml", ATTACHMENT);
    let (release, held) = latch();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let called = calls.clone();
    let c = controller(root.path(), move |r, control, sink| {
        called.lock().unwrap().push(r.clone());
        if r.mode == RunMode::Check {
            held.wait();
        }
        eml_core::run(r, control, sink)
    });
    c.stage(vec![input.clone()]).unwrap();
    pump(&c, || calls.lock().unwrap().len() == 1);
    c.start_selection();
    pump(&c, || c.window().get_view().state == BatchState::Done);
    let calls = calls.lock().unwrap();
    assert_eq!(calls[0].paths, calls[1].paths);
    assert_eq!(calls[0].output, calls[1].output);
    assert_eq!(calls[1].mode, RunMode::Create);
    drop(calls);
    release.release();
    assert_eq!(fs::read(input).unwrap(), ATTACHMENT);
}
#[test]
fn inputs_are_refused_during_create_and_replace_a_completed_batch() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    let before = c.window().get_rows().row_count();
    let another = write(root.path(), "another.eml", PLAIN);
    c.stage(vec![another.clone()]).unwrap();
    c.open_documents(vec![another.clone()]);
    assert_eq!(c.window().get_rows().row_count(), before);
    assert!(!c.inputs_enabled());
    release.release();
    pump(&c, || !c.is_busy());
    c.open_documents(vec![another]);
    assert!(c.window().get_view().confirm_ingress);
    c.window().invoke_cancel_ingress();
    assert!(!c.window().get_view().confirm_ingress);
    assert_eq!(c.window().get_rows().row_count(), before);
    let incoming = root.path().join("another.eml");
    c.open_documents(vec![incoming]);
    c.window().invoke_accept_ingress();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 1);
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().name,
        "another.eml"
    );
}
#[test]
fn stop_is_cooperative_idempotent_and_continue_uses_core_totals() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    c.stop();
    let stopped = c.window().get_view().stopping;
    assert!(stopped);
    assert!(!c.window().get_view().can_stop);
    mock_elapsed_time(Duration::from_millis(10));
    c.stop();
    release.release();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().state, BatchState::Stopped);
    assert_eq!(c.window().get_view().title, "Stopped");
    assert_eq!(c.window().get_view().summary, "3 not processed");
    assert_eq!(c.window().get_rows().row_count(), 3);
    assert!(c.window().get_rows().iter().any(|row| row.chip1 == "—"));
    assert_eq!(c.window().get_view().primary, "Continue");
    assert!(
        c.window()
            .get_view()
            .footer
            .contains("Continue checks existing copies")
    );
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().state, BatchState::Done);
    assert_eq!(c.window().get_view().title, "Finished");
    assert_eq!(c.window().get_view().progress, 1.0);
    assert!(
        c.window()
            .get_view()
            .footer
            .contains("Drop more emails to start a new batch.")
    );
    assert_eq!(fs::read(root.path().join("one.eml")).unwrap(), ATTACHMENT);
}
#[test]
fn stop_and_quit_waits_for_settle_and_quit_now_honors_five_seconds() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    assert!(!c.request_quit());
    assert!(c.window().get_view().quit);
    assert!(!c.window().get_view().quit_committed);
    c.cancel_quit();
    assert!(!c.window().get_view().quit);
    assert!(c.is_busy());
    c.request_quit();
    c.stop_and_quit();
    c.tick();
    assert!(c.window().get_view().quit_committed);
    assert!(!c.should_exit());
    assert!(!c.window().get_view().quit_now);
    mock_elapsed_time(Duration::from_millis(4999));
    c.tick();
    assert!(!c.window().get_view().quit_now);
    mock_elapsed_time(Duration::from_millis(1));
    c.tick();
    assert!(c.window().get_view().quit_now);
    c.quit_now();
    assert!(c.should_exit());
    release.release();
    pump(&c, || !c.is_busy());
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    c.request_quit();
    c.stop_and_quit();
    assert!(!c.should_exit());
    release.release();
    pump(&c, || c.should_exit());
    assert!(!c.is_busy());
}
#[test]
fn check_only_quit_never_awaits_the_read_only_thread() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = write(root.path(), "mail.eml", ATTACHMENT);
    let (release, held) = latch();
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = entered.clone();
    let c = controller(root.path(), move |r, control, sink| {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        held.wait();
        eml_core::run(r, control, sink)
    });
    c.stage(vec![input]).unwrap();
    pump(&c, || entered.load(std::sync::atomic::Ordering::SeqCst));
    assert!(c.request_quit());
    assert!(c.should_exit());
    assert!(!c.window().get_view().quit);
    release.release();
}
#[test]
fn panic_retains_report_prefix_and_a_responsive_controller() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = write(root.path(), "mail.eml", ATTACHMENT);
    let c = controller(root.path(), |r, control, sink| {
        run_with(r, control, sink, |e, t| {
            let start = r.mode == RunMode::Create && matches!(e, Event::Start(_));
            t.emit(e)?;
            assert!(!start, "scripted runner panic");
            Ok(())
        })
    });
    c.stage(vec![input]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window().get_view().banner,
        "Processing stopped unexpectedly. Results shown may be incomplete."
    );
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().status,
        "Result unknown"
    );
    assert!(
        c.window().get_view().diagnostics.is_empty(),
        "A panic has no core diagnostic"
    );
    assert!(
        ElementHandle::find_by_accessible_label(&c.window(), "Details…")
            .next()
            .is_none()
    );
    select_first(&c);
    assert!(
        !c.clipboard_text()
            .unwrap_or_default()
            .contains("Result delivery did not complete")
    );
    let target = root.path().join("panic.jsonl");
    c.start_export(target.clone());
    assert!(!c.can_save_report());
    assert!(!target.exists());
    c.start_over();
    assert_eq!(c.window().get_view().state, BatchState::Empty);
    assert!(c.inputs_enabled());
}
#[test]
fn details_come_only_from_typed_whole_run_failure() {
    use eml_core::catalog::fields;
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["good.eml"]);
    assert!(c.window().get_view().diagnostics.is_empty());
    assert!(
        ElementHandle::find_by_accessible_label(&c.window(), "Details…")
            .next()
            .is_none()
    );
    let root = tempfile::tempdir().unwrap();
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    let text = c.window().get_view().diagnostics;
    assert_eq!(
        text,
        format!(
            "{}: NO_INPUTS\n{}: collection\n{}: Discovery found no work items\n",
            fields::CODE,
            fields::PHASE,
            fields::DETAIL
        )
    );
    label(&c.window(), "Details…").mock_single_click(slint::platform::PointerEventButton::Left);
    let detail = label(&c.window(), "Processing details")
        .accessible_value()
        .unwrap();
    assert_eq!(
        detail,
        "No .eml files were found in the selected files and folders."
    );
    assert!(!detail.contains("Code:") && !detail.contains("Phase:"));
    assert_eq!(c.run_diagnostics().as_deref(), Some(text.as_str()));
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "mail.eml", ATTACHMENT);
    let invalid = root.path().join("missing-folder");
    let c = controller(root.path(), move |r, control, sink| {
        let mut r = r.clone();
        r.output = eml_core::OutputLocation::Directory(invalid.clone());
        eml_core::run(&r, control, sink)
    });
    c.stage(vec![root.path().join("mail.eml")]).unwrap();
    pump(&c, || !c.is_busy());
    let text = c.window().get_view().diagnostics;
    assert!(text.contains("Code: BIND_FAILED\nPhase: admission\nDetail: The save folder could not be opened (OS error 2)"),"{text}");
}

#[test]
fn real_missing_invalid_and_qualified_rows_keep_native_selection() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "one.eml", ATTACHMENT);
    write(root.path(), "bad.eml", b"");
    write(root.path(), "plain.eml", PLAIN);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    let good = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.name == "one.eml")
        .unwrap();
    c.window().invoke_select_email(good.key);
    assert_eq!(c.selected_original(), Some(root.path().join("one.eml")));
    assert!(c.selected_copy().is_none());
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.selected_copy(),
        Some(root.path().join("one.attachments-removed.eml"))
    );
    assert!(c.window().get_detail().can_show_copy);
    let bad = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.name == "bad.eml")
        .unwrap();
    c.window().invoke_select_email(bad.key);
    assert!(!c.window().get_detail().can_show_copy);
    assert!(c.clipboard_text().unwrap().contains("Code: MALFORMED"));
    c.start_over();
    c.window().invoke_accept_ingress();
    c.stage(vec![root.path().join("missing.eml")]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().status,
        "Can’t be read"
    );
    select_first(&c);
    assert!(
        c.window()
            .get_detail()
            .sentence
            .contains("The file or folder could not be found.")
    );
    assert!(c.clipboard_text().unwrap().contains("OS error 2"));
    assert!(!c.window().get_view().can_start);
}
#[test]
fn filter_uses_core_outcomes_and_announces_count() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "bad1.eml", b"");
    write(root.path(), "bad2.eml", b"");
    for n in 0..34 {
        write(root.path(), &format!("mail{n}.eml"), ATTACHMENT);
    }
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    let original = c.window().get_view().summary;
    c.window().invoke_toggle_problems();
    assert_eq!(c.window().get_rows().row_count(), 2);
    assert_eq!(c.window().get_view().summary, original);
    label(&c.window(), "Show problems only");
    select_first(&c);
    c.window().invoke_toggle_problems();
    assert_eq!(c.window().get_rows().row_count(), 36);
    assert_eq!(c.window().get_view().summary, original);
    c.start_selection();
    pump(&c, || !c.is_busy());
    c.window().invoke_toggle_problems();
    assert_eq!(c.window().get_rows().row_count(), 2);
    assert_eq!(c.window().get_view().title, "Finished");
}
#[test]
fn attachment_warning_alone_keeps_the_problems_filter_visible() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let signed =
        include_bytes!("../../../../tests/contract/mime/inputs/67-smime-signed-attachment.eml");
    let warning = write(root.path(), "signed.eml", signed);
    let clean = write(root.path(), "clean.eml", PLAIN);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![warning, clean]).unwrap();
    pump(&c, || !c.is_busy());

    let ui = c.window();
    assert_eq!(ui.get_rows().row_count(), 2);
    assert!(ui.get_view().can_filter);
    assert!(ui.get_view().summary.contains("1 with attachments kept"));
    assert_eq!(
        label(&ui, "Show problems only").accessible_checked(),
        Some(false)
    );
    ui.invoke_toggle_problems();
    assert_eq!(
        label(&ui, "Show problems only").accessible_checked(),
        Some(true)
    );
    assert_eq!(ui.get_rows().row_count(), 1);
    let row = ui.get_rows().row_data(0).unwrap();
    assert_eq!(row.name, "signed.eml");
    assert_eq!(row.status, "Attachments kept");
    assert_eq!(row.kept_chip, "1 kept");
    assert!(row.chip1.is_empty());
    label(&ui, "1 kept");
    assert_eq!(row.tone, eml_gui::Tone::Warn);
    select_first(&c);
    assert!(
        ui.get_detail()
            .notice
            .contains("1 attachment was kept so the signature stays valid.")
    );
    ui.invoke_toggle_problems();
    assert_eq!(ui.get_rows().row_count(), 2);

    let mixed =
        include_bytes!("../../../../tests/contract/mime/inputs/59-apple-related-photo-and-pdf.eml");
    c.stage(vec![write(root.path(), "mixed.eml", mixed)])
        .unwrap();
    pump(&c, || !c.is_busy());
    let mixed = ui
        .get_rows()
        .iter()
        .find(|row| row.name == "mixed.eml")
        .unwrap();
    assert_eq!(mixed.status, "Ready");
    assert_eq!(mixed.chip1, "Contract-signed.pdf");
    assert_eq!(mixed.kept_chip, "1 kept");
    ui.invoke_select_email(mixed.key);
    let part = ui.get_detail().parts.row_data(0).unwrap();
    assert_eq!(part.name, "Contract-signed.pdf");
    assert_eq!(
        part.reason,
        "referenced by the message, but can’t be shown there"
    );
    assert_eq!(
        ui.get_view().summary,
        "1 new copy planned · 1 with attachments kept"
    );
}

#[test]
fn completed_copy_describes_growth_from_the_note() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = include_bytes!("../../../../tests/contract/mime/inputs/45-empty-filename.eml");
    let expected = include_bytes!("../../../../tests/contract/mime/golden/45-empty-filename.eml");
    assert!(expected.len() > input.len());
    let path = write(root.path(), "small.eml", input);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![path]).unwrap();
    pump(&c, || !c.is_busy());
    select_first(&c);
    assert!(
        c.window()
            .get_detail()
            .sentence
            .contains("246 B larger (removal note).")
    );
    c.start_selection();
    pump(&c, || !c.is_busy());
    select_first(&c);
    assert!(
        c.window()
            .get_detail()
            .sentence
            .contains("246 B larger (removal note).")
    );
}

#[test]
fn filter_stays_until_successes_replace_problems() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "bad.eml", b"");
    write(root.path(), "good.eml", ATTACHMENT);
    let creates = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = creates.clone();
    let c = controller(root.path(), move |r, control, sink| {
        let first = r.mode == RunMode::Create
            && calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        run_with(r, control, sink, |e, t| {
            let item = matches!(e, Event::Item(_));
            t.emit(e)?;
            if first && item {
                control.request_stop();
            }
            Ok(())
        })
    });
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().state, BatchState::Stopped);
    c.window().invoke_toggle_problems();
    assert!(c.window().get_view().filtered);
    write(root.path(), "bad.eml", PLAIN);
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert!(!c.window().get_view().filtered);
    assert_eq!(c.window().get_rows().row_count(), 2);
}

#[test]
fn removed_concepts_are_absent_in_ready_removing_done_and_quit() {
    let forbidden = [
        "request",
        "draft",
        "session",
        "queue",
        "check only",
        "check against",
        "review",
        "close result",
        "technical details",
        "engine",
        "phase",
        "prepared",
        "force stop",
        "settings unavailable",
    ];
    let check = |ui: &MainWindow| {
        for text in labels(ui) {
            assert!(
                !forbidden.iter().any(|w| text.to_lowercase().contains(w)),
                "{text}"
            );
        }
    };
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    check(&c.window());
    c.request_quit();
    check(&c.window());
    c.cancel_quit();
    release.release();
    pump(&c, || !c.is_busy());
    check(&c.window());
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    check(&c.window());
}
#[test]
fn invalid_preferences_default_and_next_save_replaces_them() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("preferences.json");
    fs::write(&path, b"invalid").unwrap();
    let c = ready(root.path(), &["one.eml"]);
    let destination = root.path().join("copies");
    fs::create_dir(&destination).unwrap();
    c.set_destination(Some(destination.clone()));
    pump(&c, || !c.is_busy());
    let preferences = Preferences::load(path);
    assert_eq!(preferences.destination(), Some(destination.as_path()));
    assert_eq!(c.window().get_view().destination, "copies");
}
#[test]
fn selection_admission_preserves_unique_native_operands_and_bounds() {
    use eml_core::{MAX_COLLECTED_ITEMS, RequestPathError};
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let file = write(root.path(), "one.eml", ATTACHMENT);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let captured = calls.clone();
    let c = controller(root.path(), move |r, ctrl, sink| {
        captured.lock().unwrap().push(r.clone());
        if r.paths.len() == MAX_COLLECTED_ITEMS {
            ctrl.request_stop();
        }
        eml_core::run(r, ctrl, sink)
    });
    c.success("Previous batch notice");
    c.tick();
    assert_eq!(c.window().get_view().notice, "Previous batch notice");
    c.stage(vec![file.clone(), file.clone()]).unwrap();
    assert!(c.window().get_view().notice.is_empty());
    pump(&c, || !c.is_busy());
    assert_eq!(calls.lock().unwrap()[0].paths, [file]);
    assert!(matches!(
        c.stage(vec!["relative.eml".into()]),
        Err(RequestPathError::AbsoluteSelectionRequired)
    ));
    let paths = (0..=MAX_COLLECTED_ITEMS)
        .map(|n| root.path().join(format!("{n}.eml")))
        .collect();
    assert!(matches!(
        c.stage(paths),
        Err(RequestPathError::TooManyInputs)
    ));
    assert_eq!(calls.lock().unwrap().len(), 1);
    let remaining = (0..MAX_COLLECTED_ITEMS - 1)
        .map(|n| root.path().join(format!("{n}.eml")))
        .collect();
    c.stage(remaining).unwrap();
    pump(&c, || !c.is_busy());
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].paths.len(), MAX_COLLECTED_ITEMS);
    assert_eq!(calls[1].paths[0], root.path().join("one.eml"));
}
#[test]
fn keyboard_navigation_and_actions_use_current_state() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["one.eml", "two.eml", "three.eml"]);
    let ui = c.window();
    label(&ui, "one.eml. Copy saved. 1 attachment.").invoke_accessible_default_action();
    let first = ui.get_rows().row_data(0).unwrap().key;
    key(&ui, slint::platform::Key::DownArrow);
    assert_ne!(
        ui.get_rows().iter().find(|r| r.selected).unwrap().key,
        first
    );
    for (key_name, index) in [
        (slint::platform::Key::End, 2),
        (slint::platform::Key::Home, 0),
        (slint::platform::Key::PageDown, 2),
        (slint::platform::Key::PageUp, 0),
    ] {
        key(&ui, key_name);
        assert!(ui.get_rows().row_data(index).unwrap().selected);
    }
    key(&ui, slint::platform::Key::Escape);
    assert!(!ui.get_detail().visible);
    assert!(!ui.get_view().can_start);
    c.start_selection();
    assert!(!c.is_busy());
    assert_eq!(ui.get_view().state, BatchState::Done);
}

#[test]
fn output_roots_include_each_verified_copy_parent_once() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let inputs = ["first/one.eml", "first/two.eml", "second/three.eml"]
        .map(|name| write(root.path(), name, ATTACHMENT));
    let c = controller(root.path(), eml_core::run);
    c.stage(inputs.to_vec()).unwrap();
    pump(&c, || !c.is_busy());
    assert!(c.output_roots().is_empty());
    c.start_selection();
    pump(&c, || !c.is_busy());
    for path in &inputs {
        assert!(path.with_extension("attachments-removed.eml").is_file());
    }
    let expected = ["first", "second"].map(|name| root.path().join(name));
    assert_eq!(c.output_roots(), expected);
    let roots: Vec<_> = c.window().get_output_roots().iter().collect();
    assert_eq!(roots.len(), 2);
    for (actual, expected) in roots.iter().zip(expected) {
        assert_eq!(actual.label.as_str(), expected.to_str().unwrap());
    }
}
#[test]
fn failed_only_disables_button_shortcut_and_controller() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "bad.eml", b"");
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = count.clone();
    let c = controller(root.path(), move |r, control, sink| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        eml_core::run(r, control, sink)
    });
    c.stage(vec![root.path().to_owned()]).unwrap();
    assert!(c.window().get_view().can_start);
    pump(&c, || !c.is_busy());
    assert!(!c.window().get_view().can_start);
    assert_eq!(
        label(&c.window(), "Remove Attachments").accessible_enabled(),
        Some(false)
    );
    shortcut(&c.window(), slint::platform::Key::Return);
    c.start_selection();
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    c.start_over();
    c.window().invoke_accept_ingress();
    write(root.path(), "good.eml", ATTACHMENT);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().can_start);
    shortcut(&c.window(), slint::platform::Key::Return);
    pump(&c, || !c.is_busy());
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 3);
}
#[test]
fn no_inputs_and_output_overlap_are_core_failures() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().banner.contains("No .eml files"));
    assert!(!c.window().get_view().can_start);
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["one.eml"]);
    let inside = root.path().join("copies");
    fs::create_dir(&inside).unwrap();
    c.set_destination(Some(inside));
    pump(&c, || !c.is_busy());
    assert!(
        c.window()
            .get_view()
            .banner
            .contains("inside a selected folder")
    );
    assert!(!c.window().get_view().can_start);
}
#[test]
fn real_zero_one_and_five_parts_keep_a_stable_viewport() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "zero.eml", PLAIN);
    write(root.path(), "one.eml", ATTACHMENT);
    write(root.path(), "five.eml", &many_parts(5));
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    let mut heights = Vec::new();
    for (name, parts) in [("zero.eml", 0), ("one.eml", 1), ("five.eml", 5)] {
        let row = c
            .window()
            .get_rows()
            .iter()
            .find(|r| r.name == name)
            .unwrap();
        c.window().invoke_select_email(row.key);
        assert_eq!(c.window().get_detail().parts.row_count(), parts);
        mock_elapsed_time(Duration::from_millis(1));
        heights.push(label(&c.window(), "Emails").size().height);
    }
    assert!(
        heights.iter().all(|h| (h - heights[0]).abs() <= 1.),
        "{heights:?}"
    );
    for (pane, line) in [
        ("detail-pane", "detail-separator"),
        ("footer", "footer-separator"),
    ] {
        let find = |id| {
            ElementHandle::find_by_element_id(&c.window(), &format!("BatchPane::{id}"))
                .next()
                .unwrap()
        };
        assert!((find(pane).absolute_position().y - find(line).absolute_position().y).abs() <= 1.);
    }
}
fn many_parts(count: usize) -> Vec<u8> {
    let mut text="Subject: Many\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nBody\r\n".to_owned();
    for n in 0..count {
        text += &format!(
            "--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"part{n}.pdf\"\r\n\r\ncontent\r\n"
        );
    }
    text += "--x--\r\n";
    text.into_bytes()
}
#[test]
fn long_detail_and_notice_keep_actions_and_two_full_rows() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "one.eml", &many_parts(40));
    for name in ["two.eml", "three.eml", "four.eml", "five.eml"] {
        write(root.path(), name, ATTACHMENT);
    }
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    let ui = c.window();
    ui.invoke_select_email(
        ui.get_rows()
            .iter()
            .find(|r| r.name == "one.eml")
            .unwrap()
            .key,
    );
    assert_eq!(ui.get_detail().parts.row_count(), 40);
    for (width, height) in [(760., 520.), (2560., 1440.)] {
        ui.window().set_size(slint::LogicalSize::new(width, height));
        mock_elapsed_time(Duration::from_millis(1));
        for text in [
            "Start Over",
            eml_gui::platform::file_manager_label(),
            "Show Copy",
            "Show Original",
            "Copy Details",
        ] {
            inside(&label(&ui, text), width, height);
        }
        let list = assert_two_complete_rows(&ui);
        assert!(list.size().width <= 980.1);
        assert!(label(&ui, "Email details").size().height <= 200.1);
    }
    let mut view = ui.get_view();
    view.banner="A long warning that must stay visible without covering the actions or hiding the retained list.".into();
    view.notice = "Report saved.".into();
    ui.set_view(view);
    ui.window().set_size(slint::LogicalSize::new(760., 520.));
    mock_elapsed_time(Duration::from_millis(1));
    assert_two_complete_rows(&ui);
    inside(&label(&ui, "Copy Details"), 760., 520.);
}
#[test]
fn detail_header_columns_and_footer_share_the_left_edge() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["one.eml", "two.eml", "three.eml"]);
    let ui = c.window();
    ui.window().set_size(slint::LogicalSize::new(760., 520.));
    select_first(&c);
    mock_elapsed_time(Duration::from_millis(1));
    let x = label(&ui, "3 emails").absolute_position().x;
    let name = ui.get_detail().name;
    for e in [
        label(&ui, &name),
        label(&ui, "Email"),
        label(&ui, "Save copies"),
    ] {
        assert!((e.absolute_position().x - x).abs() <= 1.);
    }
    let y = label(&ui, "Email").absolute_position().y;
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert!((label(&ui, "Email").absolute_position().y - y).abs() <= 1.);
}
#[test]
fn resource_conflict_notice_survives_check_create_and_existing_verification() {
    init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let input =
        include_bytes!("../../../../tests/contract/mime/inputs/39-mixed-resource-conflict.eml");
    let path = write(dir.path(), "resources.eml", input);
    let c = controller(dir.path(), eml_core::run);
    for status in ["Ready", "Copy saved", "Copy already exists"] {
        if status != "Copy saved" {
            c.stage(vec![path.clone()]).unwrap();
            pump(&c, || !c.is_busy());
        }
        if status != "Ready" {
            c.start_selection();
            pump(&c, || !c.is_busy());
        }
        select_first(&c);
        let ui = c.window();
        assert_eq!(ui.get_rows().row_data(0).unwrap().status, status);
        let detail = ui.get_detail();
        assert!(
            detail
                .notice
                .contains("Kept: conflict.png (shown in the message)")
        );
        assert_eq!(detail.parts.row_count(), 1);
        assert!(
            c.clipboard_text()
                .unwrap()
                .contains("Kept: conflict.png (shown in the message)")
        );
    }
}

#[test]
#[ignore = "Manual production-view captures; set GUI_CAPTURE_DIR"]
fn capture_one_list_states() {
    let directory = PathBuf::from(
        std::env::var("GUI_CAPTURE_DIR").expect("Set GUI_CAPTURE_DIR for capture output"),
    );
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            renderer_name: Some("software".into()),
            ..Default::default()
        },
    )))
    .unwrap();
    fs::create_dir_all(&directory).unwrap();
    for (theme, scheme) in [
        ("light", slint::language::ColorScheme::Light),
        ("dark", slint::language::ColorScheme::Dark),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (c, release) = gate(root.path());
        let ui = c.window();
        ui.window().set_size(slint::LogicalSize::new(1080., 700.));
        ui.global::<Palette>().set_color_scheme(scheme);
        capture(&ui, &directory, &format!("removing-{theme}"));
        release.release();
        pump(&c, || !c.is_busy());
        select_first(&c);
        capture(&ui, &directory, &format!("done-{theme}"));
        ui.window().set_size(slint::LogicalSize::new(760., 520.));
        capture(&ui, &directory, &format!("done-{theme}-narrow"));
        ui.window().set_size(slint::LogicalSize::new(1080., 700.));
        c.start_over();
        ui.invoke_accept_ingress();
        capture(&ui, &directory, &format!("empty-{theme}"));
        fs::remove_file(root.path().join("one.attachments-removed.eml")).unwrap();
        c.stage(vec![root.path().to_owned()]).unwrap();
        pump(&c, || !c.is_busy());
        select_first(&c);
        capture(&ui, &directory, &format!("ready-{theme}"));
        ui.window().set_size(slint::LogicalSize::new(760., 520.));
        capture(&ui, &directory, &format!("ready-{theme}-narrow"));
        c.start_over();
        ui.invoke_accept_ingress();
        let empty = root.path().join("empty");
        fs::create_dir(&empty).unwrap();
        c.stage(vec![empty]).unwrap();
        pump(&c, || !c.is_busy());
        ui.window().set_size(slint::LogicalSize::new(1080., 700.));
        label(&ui, "Details…").mock_single_click(slint::platform::PointerEventButton::Left);
        capture(&ui, &directory, &format!("processing-details-{theme}"));
    }
}

#[test]
fn chips_size_and_status_share_row_centre() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["one.eml"]);
    let ui = c.window();
    let row = label(&ui, "one.eml. Ready. 1 attachment.");
    let centre = row.absolute_position().y + row.size().height / 2.0;
    for text in ["report.pdf", "1.0 kB → 834 B", "Ready"] {
        let e = label(&ui, text);
        assert!(
            (e.absolute_position().y + e.size().height / 2.0 - centre).abs() <= 1.0,
            "{text} centre differs from row centre {centre}: {:?} {:?}",
            e.absolute_position(),
            e.size()
        );
    }
    let dot = ElementHandle::find_by_element_type_name(&ui, "ToneDot")
        .next()
        .unwrap();
    assert!((dot.absolute_position().y + dot.size().height / 2.0 - centre).abs() <= 1.0);
    let source =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/batch.slint")).unwrap();
    let row = source
        .split("for row[")
        .nth(1)
        .unwrap()
        .split("TouchArea")
        .next()
        .unwrap();
    assert!(
        !row.contains("border-width:"),
        "Rows must have no border: {row}"
    );
}

#[test]
fn destination_popup_tracks_control_at_all_widths() {
    use i_slint_core::window::{PopupWindowLocation, WindowInner};
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["one.eml"]);
    let ui = c.window();
    for width in [760.0, 1080.0, 1920.0] {
        ui.window().set_size(slint::LogicalSize::new(width, 700.0));
        mock_elapsed_time(Duration::from_millis(1));
        let button = label(&ui, "Next to originals");
        let x = button.absolute_position().x;
        button.mock_single_click(slint::platform::PointerEventButton::Left);
        mock_elapsed_time(Duration::from_millis(1));
        let inner = WindowInner::from_pub(ui.window());
        let popups = inner.active_popups();
        let PopupWindowLocation::ChildWindow(position) = &popups.last().unwrap().location else {
            panic!("Testing popup must be in the window");
        };
        assert!(
            (position.x - x).abs() <= 1.0,
            "width {width}: popup x={}, button x={x}",
            position.x
        );
        drop(popups);
        label(&ui, "Next to originals")
            .mock_single_click(slint::platform::PointerEventButton::Left);
    }
}

#[test]
fn missing_and_unprocessed_are_not_conflated() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["one.eml", "two.eml", "three.eml"]);
    fs::remove_file(root.path().join("two.eml")).unwrap();
    fs::remove_file(root.path().join("three.eml")).unwrap();
    c.start_selection();
    pump(&c, || !c.is_busy());
    let statuses: Vec<_> = c
        .window()
        .get_rows()
        .iter()
        .map(|r| r.status.to_string())
        .collect();
    assert_eq!(
        statuses
            .iter()
            .filter(|s| s.as_str() == "No longer found")
            .count(),
        2
    );
    assert!(statuses.contains(&"Copy saved".into()));
    assert!(c.window().get_view().summary.contains("2 no longer found"));
}
#[test]
fn stopped_totals_include_work_without_preview_rows_and_continue() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "one.eml", ATTACHMENT);
    let directory = root.path().to_owned();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let creates = calls.clone();
    let c = controller(root.path(), move |r, control, sink| {
        let first = r.mode == RunMode::Create
            && creates.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        if first {
            write(&directory, "two.eml", PLAIN);
            write(&directory, "three.eml", PLAIN);
        }
        run_with(r, control, sink, |e, t| {
            let start = matches!(e, Event::Start(_));
            t.emit(e)?;
            if first && start {
                control.request_stop();
            }
            Ok(())
        })
    });
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 1);
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().state, BatchState::Stopped);
    assert_eq!(c.window().get_view().summary, "3 not processed");
    assert_eq!(c.window().get_rows().row_count(), 3);
    assert!(c.window().get_rows().iter().any(|row| row.chip1 == "—"));
    assert!(c.window().get_view().can_start);
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 3);
    assert_eq!(c.window().get_view().title, "Finished");
}
#[test]
fn check_failures_do_not_become_current_while_create_is_held() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    let bad = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.name == "three.eml")
        .unwrap();
    assert_eq!(bad.status, "Waiting");
    assert!(c.window().get_view().problems.is_empty());
    let good = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.name == "one.eml")
        .unwrap();
    assert_eq!(good.status, "Waiting");
    release.release();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window()
            .get_rows()
            .iter()
            .find(|r| r.name == "three.eml")
            .unwrap()
            .status,
        "Not an email"
    );
}
#[test]
fn continue_keeps_saved_rows_until_current_core_results_arrive() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    for name in ["one.eml", "two.eml"] {
        write(root.path(), name, ATTACHMENT);
    }
    let creates = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = creates.clone();
    let (release, held) = latch();
    let c = controller(root.path(), move |r, control, sink| {
        let attempt = if r.mode == RunMode::Create {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        } else {
            usize::MAX
        };
        run_with(r, control, sink, |e, t| {
            let item = matches!(e, Event::Item(_));
            let start = matches!(e, Event::Start(_));
            t.emit(e)?;
            if attempt == 0 && item {
                control.request_stop();
            }
            if attempt == 1 && start {
                held.wait();
            }
            Ok(())
        })
    });
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().state, BatchState::Stopped);
    let saved = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.status == "Copy saved")
        .unwrap()
        .name;
    c.start_selection();
    pump(&c, || {
        c.window()
            .get_view()
            .progress_text
            .starts_with("0 of 2 done")
    });
    assert_eq!(
        c.window()
            .get_rows()
            .iter()
            .find(|r| r.name == saved)
            .unwrap()
            .status,
        "Copy saved"
    );
    release.release();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window()
            .get_rows()
            .iter()
            .find(|r| r.name == saved)
            .unwrap()
            .status,
        "Copy saved"
    );
    assert!(c.window().get_view().summary.contains("2 attachments"));
    assert!(c.window().get_view().summary.contains("saved"));
    let target = root.path().join("batch.jsonl");
    c.start_export(target.clone());
    pump(&c, || !c.is_busy());
    let bytes = fs::read(target).unwrap();
    eml_protocol::records::validate_batch(&bytes).unwrap();
    let runs: Vec<_> = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(
            |line| match eml_protocol::records::decode_record(line).unwrap() {
                eml_protocol::records::EventRecord::Start(start) => {
                    Some((start.run.ordinal, start.run.kind))
                }
                _ => None,
            },
        )
        .collect();
    use eml_protocol::RunKind;
    assert_eq!(
        runs,
        [
            (1, RunKind::Check),
            (2, RunKind::Create),
            (3, RunKind::Continue)
        ]
    );
}
#[test]
fn refused_and_ready_sizes_render_from_the_same_projection_at_both_widths() {
    use i_slint_core::{
        item_tree::ItemRc,
        items::{ComplexText, SimpleText},
        window::WindowInner,
    };

    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let ready = write(root.path(), "ready.eml", ATTACHMENT);
    let prefix = format!("X-Size-Test: {}\r\n", "x".repeat(300));
    let blocked = write(
        root.path(),
        "blocked.eml",
        &[prefix.as_bytes(), ATTACHMENT].concat(),
    );
    write(root.path(), "blocked.attachments-removed.eml", PLAIN);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![ready, blocked]).unwrap();
    pump(&c, || !c.is_busy());
    let ui = c.window();
    let rows = ui.get_rows();
    let ready = rows.iter().find(|row| row.name == "ready.eml").unwrap();
    let blocked = rows.iter().find(|row| row.name == "blocked.eml").unwrap();
    assert!(ready.size_reduction_known && !ready.copy_size.is_empty());
    assert!(ready.description.contains('→'));
    assert!(!blocked.size_reduction_known && blocked.copy_size.is_empty());
    assert_eq!(blocked.size_text, blocked.source_size);
    assert!(blocked.description.ends_with(blocked.source_size.as_str()));
    assert!(!blocked.description.contains('→'));
    let inner = WindowInner::from_pub(ui.window());
    for (width, wide) in [(760., false), (1080., true)] {
        ui.window().set_size(slint::LogicalSize::new(width, 550.));
        mock_elapsed_time(Duration::from_millis(1));
        let mut text = Vec::new();
        let _ = ItemRc::new_root(inner.component()).visit_descendants(|item| {
            if let Some(label) = item.downcast::<ComplexText>() {
                text.push(label.as_pin_ref().text());
            } else if let Some(label) = item.downcast::<SimpleText>() {
                text.push(label.as_pin_ref().text());
            }
            std::ops::ControlFlow::<()>::Continue(())
        });
        assert_eq!(
            text.contains(&format!("{} → ", ready.source_size).into()),
            wide
        );
        assert_eq!(text.contains(&blocked.source_size), wide);
        assert!(!text.contains(&format!("{} → ", blocked.source_size).into()));
    }
}

#[test]
fn status_column_fits_the_full_label_at_minimum_and_default_widths() {
    use eml_core::catalog::{EARLIER_COPY, Outcome};
    use i_slint_core::{
        item_tree::ItemRc,
        items::{ComplexText, SimpleText},
        layout::Orientation,
        window::WindowInner,
    };
    use std::{ops::ControlFlow, rc::Rc};

    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = write(root.path(), "clean.eml", b"Subject: Clean\r\n\r\nBody\r\n");
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![input]).unwrap();
    pump(&c, || !c.is_busy());
    let ui = c.window();
    let original = ui.get_rows().row_data(0).unwrap();
    let statuses = [
        Outcome::Ready,
        Outcome::NoChange,
        Outcome::CopySaved,
        Outcome::AlreadyExists,
        Outcome::WillVerify,
        Outcome::NeedsChecking,
        Outcome::CopyUnverified,
        Outcome::Unknown,
        Outcome::Stopped,
        Outcome::NotProcessed,
    ]
    .into_iter()
    .chain(
        eml_core::ErrorCode::ALL
            .iter()
            .copied()
            .map(Outcome::Failed),
    )
    .map(|outcome| outcome.short_label_for(None))
    .chain([
        EARLIER_COPY,
        "Source folder unavailable",
        "Save folder unavailable",
        "Save folder conflict",
        "Can’t read existing copy",
    ]);

    let inner = WindowInner::from_pub(ui.window());
    for (width, height) in [(760., 520.), (1080., 700.)] {
        ui.window().set_size(slint::LogicalSize::new(width, height));
        for status in statuses.clone() {
            let mut row = original.clone();
            row.status = status.into();
            ui.set_rows(Rc::new(slint::VecModel::from(vec![row])).into());
            mock_elapsed_time(Duration::from_millis(1));
            let mut measured = None;
            let _ = ItemRc::new_root(inner.component()).visit_descendants(|item| {
                if item
                    .downcast::<ComplexText>()
                    .is_some_and(|text| text.as_pin_ref().text().as_str() == status)
                    || item
                        .downcast::<SimpleText>()
                        .is_some_and(|text| text.as_pin_ref().text().as_str() == status)
                {
                    let size = item.geometry().size;
                    let required = item
                        .borrow()
                        .as_ref()
                        .layout_info(
                            Orientation::Horizontal,
                            size.height,
                            &inner.window_adapter(),
                            item,
                        )
                        .preferred;
                    measured = Some((size.width, required));
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            });
            let (allocated, required) =
                measured.unwrap_or_else(|| panic!("Missing status: {status}"));
            let tolerance = 1.0 / ui.window().scale_factor();
            assert!(
                required > 0. && allocated + tolerance >= required,
                "{status} at {width}px: allocated {allocated}px, shaped width {required}px"
            );
        }
    }
}

#[test]
fn deep_folder_keeps_its_end_and_accessible_full_label() {
    use i_slint_core::{
        item_tree::ItemRc,
        items::{ComplexText, SimpleText},
        layout::Orientation,
        window::WindowInner,
    };
    use std::ops::ControlFlow;

    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let folder = root
        .path()
        .join("a-very-long-branch-name".repeat(5))
        .join("Inbox");
    let input = write(&folder, "one.eml", ATTACHMENT);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![input]).unwrap();
    pump(&c, || !c.is_busy());
    c.window()
        .window()
        .set_size(slint::LogicalSize::new(760., 520.));
    mock_elapsed_time(Duration::from_millis(1));
    let row = c.window().get_rows().row_data(0).unwrap();
    assert_eq!(row.folder_suffix, "Inbox");
    assert_eq!(
        format!("{}{}", row.folder_prefix, row.folder_suffix),
        row.folder.as_str()
    );
    let suffix = label(&c.window(), "Inbox");
    let folder_label = label(&c.window(), &row.folder);
    let window = c.window();
    let inner = WindowInner::from_pub(window.window());
    let mut suffix_items = Vec::new();
    let _ = ItemRc::new_root(inner.component()).visit_descendants(|item| {
        let matches = item
            .downcast::<ComplexText>()
            .is_some_and(|text| text.as_pin_ref().text().as_str() == row.folder_suffix.as_str())
            || item.downcast::<SimpleText>().is_some_and(|text| {
                text.as_pin_ref().text().as_str() == row.folder_suffix.as_str()
            });
        if matches {
            suffix_items.push(item.clone());
        }
        ControlFlow::<()>::Continue(())
    });
    assert_eq!(
        suffix_items.len(),
        1,
        "Identify the actual suffix text item"
    );
    let suffix_item = &suffix_items[0];
    let required = suffix_item
        .borrow()
        .as_ref()
        .layout_info(
            Orientation::Horizontal,
            suffix_item.geometry().size.height,
            &inner.window_adapter(),
            suffix_item,
        )
        .preferred;
    assert!(
        required > 0.0,
        "Suffix has a positive shaped width: {required}"
    );
    // The toolkit rounds text metrics and layout edges to physical pixels.
    let rounding_tolerance = 1.0 / window.window().scale_factor();
    let fits = || suffix_item.geometry().size.width + rounding_tolerance >= required;
    assert!(
        fits(),
        "Complete suffix must fit: allocated={}, shaped={required}, tolerance={rounding_tolerance}",
        suffix_item.geometry().size.width
    );
    let position = suffix.absolute_position();
    let size = suffix.size();
    let folder_position = folder_label.absolute_position();
    let folder_size = folder_label.size();
    assert!(
        position.x >= folder_position.x - rounding_tolerance
            && position.y >= folder_position.y - rounding_tolerance
            && position.x + size.width
                <= folder_position.x + folder_size.width + rounding_tolerance
            && position.y + size.height
                <= folder_position.y + folder_size.height + rounding_tolerance,
        "Suffix {position:?} {size:?} must stay within folder row {folder_position:?} {folder_size:?}"
    );
    // A real collapsed text allocation must be rejected by the same extent check.
    if let Some(text) = suffix_item.downcast::<ComplexText>() {
        text.as_pin_ref().width.set(Default::default());
    } else {
        suffix_item
            .downcast::<SimpleText>()
            .unwrap()
            .as_pin_ref()
            .width
            .set(Default::default());
    }
    assert!(!fits(), "Collapsed suffix must fail the full-width check");
}
#[test]
#[cfg(unix)]
fn native_units_controls_and_distinct_paths_never_use_lossy_display_for_actions() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let a = root
        .path()
        .join(OsString::from_vec(b"odd-\xff.eml".to_vec()));
    let b = root
        .path()
        .join(OsString::from_vec(b"odd-\xfe.eml".to_vec()));
    let controls = write(root.path(), "line\n\u{202e}.eml", ATTACHMENT);
    // Missing native operands work on filesystems that reject creating these bytes.
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![a.clone(), b]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 2);
    let keys: std::collections::HashSet<_> = c.window().get_rows().iter().map(|r| r.key).collect();
    assert_eq!(keys.len(), 2);
    let row = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.name == "odd-<0xFF>.eml")
        .unwrap();
    c.window().invoke_select_email(row.key);
    assert_eq!(c.selected_original(), Some(a));
    let details = c.clipboard_text().unwrap();
    assert!(details.contains("odd-<0xFF>.eml"));
    assert!(!details.contains('�'));
    c.start_over();
    c.window().invoke_accept_ingress();
    c.stage(vec![controls]).unwrap();
    pump(&c, || !c.is_busy());
    select_first(&c);
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().name,
        r"line<U+000A><U+202E>.eml"
    );
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(
        fs::read(c.selected_copy().unwrap()).unwrap(),
        include_bytes!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml")
    );
}

#[test]
fn headers_and_first_row_stay_fixed_across_run_and_filter_states() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (c, release) = gate(root.path());
    let ui = c.window();
    let y = label(&ui, "Email").absolute_position().y;
    let row_y = label(&ui, "one.eml. Waiting. 1 attachment.")
        .absolute_position()
        .y;
    release.release();
    pump(&c, || !c.is_busy());
    assert!((label(&ui, "Email").absolute_position().y - y).abs() <= 1.);
    assert!(
        (label(&ui, "one.eml. Copy saved. 1 attachment.")
            .absolute_position()
            .y
            - row_y)
            .abs()
            <= 1.
    );
    ui.invoke_toggle_problems();
    assert!((label(&ui, "Email").absolute_position().y - y).abs() <= 1.);
    assert!(
        (label(&ui, "three.eml. Not an email. Attachments are unknown.")
            .absolute_position()
            .y
            - row_y)
            .abs()
            <= 1.
    );
    ui.invoke_toggle_problems();
    c.start_over();
    c.window().invoke_accept_ingress();
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert!((label(&ui, "Email").absolute_position().y - y).abs() <= 1.);
    assert!(
        (label(
            &ui,
            "one.eml. Copy exists and will be verified. 1 attachment."
        )
        .absolute_position()
        .y - row_y)
            .abs()
            <= 1.
    );
}
#[test]
fn selection_filter_and_escape_keep_or_clear_the_native_identity() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = ready(root.path(), &["one.eml", "two.eml"]);
    write(root.path(), "bad.eml", b"");
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    let good = c
        .window()
        .get_rows()
        .iter()
        .find(|r| r.name == "one.eml")
        .unwrap();
    c.window().invoke_select_email(good.key.clone());
    assert!(c.window().get_detail().visible);
    c.window().invoke_select_email(good.key.clone());
    assert!(!c.window().get_detail().visible);
    c.window().invoke_select_email(good.key);
    c.window().invoke_toggle_problems();
    assert!(c.selected_original().is_none());
    assert_eq!(c.window().get_rows().row_count(), 1);
    select_first(&c);
    assert_eq!(c.selected_original(), Some(root.path().join("bad.eml")));
    c.window().invoke_toggle_problems();
    assert_eq!(c.selected_original(), Some(root.path().join("bad.eml")));
    c.window().invoke_clear_selected();
    assert!(c.selected_original().is_none());
}

#[test]
fn request_banner_uses_the_plain_folder_explanation() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let input = write(root.path(), "mail.eml", ATTACHMENT);
    let missing = root.path().join("missing");
    let mut preferences = Preferences::load(root.path().join("preferences.json"));
    preferences.set_destination(Some(missing.clone())).unwrap();
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![input]).unwrap();
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().banner.contains(&format!(
        "The save folder isn’t available: {}. Check that it exists and is connected, or use another folder.",
        missing.display()
    )));
}
#[test]
fn unavailable_destination_keeps_checked_rows_and_offers_recheck() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let inputs = ["notes.eml", "agenda.eml"].map(|name| write(root.path(), name, ATTACHMENT));
    let missing = root.path().join("missing");
    let c = controller(root.path(), |request, control, sink| match request.mode {
        RunMode::Check => eml_core::preview(request, control, sink),
        RunMode::Create => eml_core::run(request, control, sink),
    });
    c.stage(inputs.to_vec()).unwrap();
    c.set_destination(Some(missing.clone()));
    pump(&c, || !c.is_busy());
    let rows = c.window().get_rows();
    assert_eq!(rows.row_count(), 2);
    assert!(
        rows.iter()
            .all(|row| row.status == "Waiting for save folder" && row.chip1 == "report.pdf")
    );
    for row in rows.iter() {
        c.window().invoke_select_email(row.key);
        assert!(c.window().get_detail().sentence.contains(
            "The save folder needs to be available before its copy names can be checked."
        ));
    }
    assert!(c.window().get_view().can_start);
    assert_eq!(c.window().get_view().primary, "Check Again");
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().primary, "Check Again");
    assert!(!missing.exists());

    fs::create_dir(&missing).unwrap();
    c.set_destination(Some(missing.clone()));
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().can_start);
    c.start_selection();
    pump(&c, || !c.is_busy());
    for name in [
        "notes.attachments-removed.eml",
        "agenda.attachments-removed.eml",
    ] {
        assert!(missing.join(name).is_file());
    }
}

#[test]
fn destination_footer_distinguishes_mirror_structure_from_file_names() {
    init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let folder = root.join("selected");
    let source = write(&folder, "nested/one.eml", ATTACHMENT);
    let destination = root.join("save");
    fs::create_dir(&destination).unwrap();
    for (input, mirror, hint) in [
        (folder, true, "Copies keep the folder structure."),
        (
            source,
            false,
            "as name.attachments-removed.eml · never overwrites",
        ),
    ] {
        let c = reviewed_controller(root);
        c.stage(vec![input]).unwrap();
        c.set_destination(Some(destination.clone()));
        pump(&c, || !c.is_busy());
        let ui = c.window();
        assert_eq!(ui.get_view().mirrors_folders, mirror);
        label(&ui, &format!("{} · {hint}", destination.display()));
    }
}

#[test]
fn unreadable_settings_filter_and_action_scope_are_visible() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("preferences.json"),
        br#"{"recent_destinations":[],"last_destination":{"encoding":"unix-bytes","base64":"L3RtcA=="}}"#,
    )
    .unwrap();
    write(root.path(), "one.eml", ATTACHMENT);
    write(root.path(), "two.eml", ATTACHMENT);
    write(root.path(), "bad.eml", b"");
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window().get_view().footer_notice,
        "Saved settings couldn’t be read. Choose a save option to replace them."
    );
    assert_eq!(c.window().get_view().primary, "Remove Attachments");
    c.window().invoke_toggle_problems();
    assert_eq!(
        label(&c.window(), "Show problems only").accessible_checked(),
        Some(true)
    );
    assert_eq!(c.window().get_rows().row_count(), 1);
    assert_eq!(c.window().get_view().primary, "Remove from Full Batch");
    c.window().invoke_toggle_problems();
    c.set_destination(None);
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().footer_notice.is_empty());
}
#[test]
fn failed_settings_save_keeps_session_choice_and_warns_until_retry_succeeds() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let prefs_path = root.path().join("preferences.json");
    fs::create_dir(&prefs_path).unwrap();
    let original = write(&prefs_path, "marker", b"leave this directory intact");
    let output = root.path().join("copies");
    fs::create_dir(&output).unwrap();
    let input = write(root.path(), "one.eml", ATTACHMENT);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![input]).unwrap();
    pump(&c, || !c.is_busy());

    c.set_destination(Some(output.clone()));
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().destination, "copies");
    assert!(c.window().get_view().notice.contains("OS error"));
    assert_eq!(fs::read(&original).unwrap(), b"leave this directory intact");

    let report = root.path().join("report.jsonl");
    c.start_export(report.clone());
    pump(&c, || report.is_file() && !c.is_busy());
    mock_elapsed_time(Duration::from_secs(7));
    c.tick();
    assert_eq!(c.window().get_view().notice.as_str(), "Report saved.");
    c.window().invoke_dismiss_notice();
    let warning = "Settings couldn’t be saved. Your choices apply for this session. Choose a save option to try again.";
    assert_eq!(c.window().get_view().notice, warning);
    assert_eq!(fs::read(original).unwrap(), b"leave this directory intact");

    fs::rename(&prefs_path, root.path().join("previous-settings")).unwrap();
    c.set_destination(Some(output.clone()));
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().notice.is_empty());
    let saved = Preferences::load(prefs_path);
    assert_eq!(saved.destination(), Some(output.as_path()));
    assert_eq!(saved.last_report_folder(), Some(root.path()));
}

#[test]
fn create_rejection_preserves_folder_recovery_without_dropping_inputs() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("copies");
    fs::create_dir(&output).unwrap();
    let input = write(root.path(), "one.eml", ATTACHMENT);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![input]).unwrap();
    pump(&c, || !c.is_busy());
    c.set_destination(Some(output.clone()));
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().can_start);
    fs::remove_dir(output).unwrap();
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_rows().row_count(), 1);
    assert_eq!(c.window().get_view().state, BatchState::Ready);
    assert!(c.window().get_view().can_start);
    assert_eq!(c.window().get_view().primary, "Check Again");
    c.set_destination(None);
    pump(&c, || !c.is_busy());
    assert!(c.window().get_view().can_start);
}

#[test]
fn collection_refusals_use_core_verdict_and_guidance() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("mail");
    fs::create_dir(&source).unwrap();
    write(&source, "one.eml", ATTACHMENT);
    let output = source.join("copies");
    fs::create_dir(&output).unwrap();
    let mut p = Preferences::load(root.path().join("preferences.json"));
    p.set_destination(Some(output.clone())).unwrap();
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![source.clone()]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window().get_view().banner,
        format!(
            "The save folder is inside a selected folder: {}. Use a save folder outside the selected folders.",
            output.display()
        )
    );
    drop(c);
    let root = tempfile::tempdir().unwrap();
    let folder =
        (0..eml_core::MAX_WALK_DEPTH).fold(root.path().to_owned(), |path, _| path.join("x"));
    fs::create_dir_all(&folder).unwrap();
    write(&folder, "mail.eml", PLAIN);
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().title, "Selection too deep");
    assert_eq!(
        c.window().get_view().banner,
        "Folders are nested more than 64 levels deep. Process a shallower folder."
    );
    assert!(!c.window().get_view().can_start);
    assert!(c.window().get_view().summary.is_empty());
}
#[test]
fn item_limit_refusal_keeps_the_threshold_in_the_guidance() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("many");
    fs::create_dir(&folder).unwrap();
    let limit = eml_core::MAX_COLLECTED_ITEMS;
    for index in 0..=limit {
        fs::File::create(folder.join(format!("{index}.eml"))).unwrap();
    }

    let c = controller(root.path(), |request, control, sink| {
        run_with(request, control, sink, |event, downstream| match event {
            Event::Start(start) => {
                let mut start = start.clone();
                start.known = Default::default();
                downstream.emit(Event::Start(&start))
            }
            event => downstream.emit(event),
        })
    });
    c.stage(vec![folder]).unwrap();
    pump(&c, || !c.is_busy());

    let view = c.window().get_view();
    assert_eq!(view.title, "Selection too large");
    assert_eq!(
        view.banner,
        "More than 32,768 emails. Process the folder in parts."
    );
    assert!(!view.can_start);
}

#[test]
fn gui_saved_and_existing_failures_share_the_core_headline() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    for n in 0..17 {
        write(root.path(), &format!("ok{n}.eml"), ATTACHMENT);
    }
    for n in 0..6 {
        write(root.path(), &format!("bad{n}.eml"), b"");
    }
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().problem, "6 can’t be copied");
    assert!(!c.window().get_view().summary.contains("6 can’t be copied"));
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().title, "Finished");
    assert_eq!(c.window().get_view().problem, "6 can’t be copied");
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert_eq!(c.window().get_view().title, "Finished");
    assert!(
        c.window()
            .get_view()
            .summary
            .starts_with("17 already existed")
    );
}

#[test]
fn desktop_failure_labels_and_file_destination_are_truthful() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let empty = write(root.path(), "empty.eml", b"");
    let damaged = write(
        root.path(),
        "damaged.eml",
        include_bytes!("../../../../tests/contract/mime/inputs/18-incomplete-multipart.eml"),
    );
    let target = root.path().join("file");
    std::fs::write(&target, b"owned").unwrap();
    let c = controller(root.path(), eml_core::run);
    c.stage(vec![empty, damaged]).unwrap();
    pump(&c, || !c.is_busy());
    let rows = c.window().get_rows();
    let statuses: Vec<_> = rows.iter().map(|r| r.status.to_string()).collect();
    assert!(statuses.iter().any(|s| s == "Not an email"), "{statuses:?}");
    assert!(
        statuses.iter().any(|s| s == "Damaged email"),
        "{statuses:?}"
    );
    let empty_row = rows.iter().find(|r| r.status == "Not an email").unwrap();
    c.window().invoke_select_email(empty_row.key);
    assert_eq!(
        c.window().get_detail().sentence,
        "This file isn’t an email. It may be empty or a different kind of file."
    );
    c.set_destination(Some(target.clone()));
    pump(&c, || !c.is_busy());
    assert_eq!(
        c.window().get_view().destination_full,
        target.to_str().unwrap()
    );
    assert!(c.window().get_view().banner.contains(&format!(
        "{} isn’t a folder. Use a folder for the copies.",
        target.display()
    )));
}

#[test]
fn saving_the_pending_batch_report_accepts_ingress_after_the_write() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let c = done(root.path(), &["old.eml"]);
    let incoming = write(root.path(), "incoming.eml", PLAIN);
    c.open_documents(vec![incoming.clone()]);
    assert!(c.window().get_view().confirm_ingress);
    let report = root.path().join("saved.jsonl");
    c.start_export(report.clone());
    pump(&c, || !c.is_busy());
    assert!(!c.window().get_view().confirm_ingress);
    assert_eq!(
        c.window().get_rows().row_data(0).unwrap().name,
        "incoming.eml"
    );
    let captured = fs::read_to_string(report).unwrap();
    assert!(captured.contains("old.eml"));
    assert!(!captured.contains("incoming.eml"));
}

#[test]
fn refusal_before_create_preparation_clears_check_estimates() {
    init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let inside = root.path().join("inside");
    fs::create_dir(&inside).unwrap();
    write(root.path(), "mail.eml", ATTACHMENT);
    let output = inside.clone();
    let c = controller(root.path(), move |request, control, sink| {
        let mut request = request.clone();
        if request.mode == RunMode::Create {
            request.output = eml_core::OutputLocation::Directory(output.clone());
        }
        eml_core::run(&request, control, sink)
    });
    c.stage(vec![root.path().to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());
    let row = c.window().get_rows().row_data(0).unwrap();
    assert_eq!(row.status, "Not processed");
    assert_eq!(row.chip1, "—");
    assert!(row.source_size.is_empty());
    assert!(row.copy_size.is_empty());
    assert!(c.window().get_view().summary.is_empty());
    c.window().invoke_select_email(row.key);
    assert!(
        c.window()
            .get_detail()
            .sentence
            .contains("The run ended before this email was processed.")
    );

    assert!(
        c.window()
            .get_view()
            .banner
            .contains("inside a selected folder")
    );
}

#[test]
fn saved_check_or_stopped_report_does_not_cover_finished_create() {
    init_no_event_loop();
    for stopped in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let c = if stopped {
            let (c, release) = gate(root.path());
            c.stop();
            release.release();
            pump(&c, || !c.is_busy());
            assert_eq!(c.window().get_view().state, BatchState::Stopped);
            c
        } else {
            ready(root.path(), &["one.eml"])
        };
        let report = root.path().join("previous.jsonl");
        c.start_export(report.clone());
        pump(&c, || !c.is_busy());
        let prior = fs::read_to_string(report).unwrap();
        assert!(prior.contains("\"check\":true"));
        assert_eq!(prior.contains("\"kind\":\"create\""), stopped);
        if stopped {
            assert!(prior.contains("\"interrupted\":true"));
        }

        c.start_selection();
        pump(&c, || !c.is_busy());
        assert_eq!(c.window().get_view().state, BatchState::Done);
        assert!(root.path().join("one.attachments-removed.eml").exists());

        c.open_documents(vec![write(root.path(), "incoming.eml", PLAIN)]);
        assert!(c.window().get_view().confirm_ingress);
        assert_eq!(c.window().get_view().state, BatchState::Done);
        assert!(
            c.window()
                .get_rows()
                .iter()
                .any(|row| row.name == "one.eml")
        );
    }
}

fn reviewed_controller(root: &Path) -> Rc<DesktopController> {
    let c = DesktopController::new_reviewed(root.to_owned(), Preferences::load(root.join("prefs")))
        .unwrap();
    c.window()
        .window()
        .set_size(slint::LogicalSize::new(760., 550.));
    c.window().show().unwrap();
    c
}

#[test]
fn desktop_rechecks_late_input_without_copying_until_second_activation() {
    init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let a = write(root, "01.eml", ATTACHMENT);
    let bad = write(root, "broken.eml", b"");
    let copy_a = root.join("01.attachments-removed.eml");
    let copy_b = root.join("02.attachments-removed.eml");
    let c = reviewed_controller(root);
    let ui = c.window();
    c.stage(vec![root.to_owned()]).unwrap();
    assert!(!ui.get_view().can_start);
    ui.invoke_start_selection();
    pump(&c, || !c.is_busy());
    assert!(ui.get_view().can_start);
    assert!(ui.get_view().summary.contains("1 new copy planned"));

    ui.invoke_toggle_problems();
    assert!(ui.get_view().filtered);
    assert_eq!(ui.get_rows().row_count(), 1);
    let primary = label(&ui, "Remove from Full Batch");
    assert_eq!(primary.accessible_enabled(), Some(true));
    assert!(primary.absolute_position().x + primary.size().width <= 760.);
    let b = write(root, "02.eml", ATTACHMENT);

    ui.invoke_start_selection();
    assert_eq!(
        ui.get_view().progress_text,
        "Rechecking 2 emails before saving…"
    );
    pump(&c, || !c.is_busy());
    assert!(!copy_a.exists() && !copy_b.exists());
    assert_eq!(fs::read(&a).unwrap(), ATTACHMENT);
    assert_eq!(fs::read(&b).unwrap(), ATTACHMENT);
    assert!(fs::read(bad).unwrap().is_empty());
    assert!(!ui.get_view().filtered);
    assert_eq!(
        ui.get_view()
            .banner
            .matches("No copies were written.")
            .count(),
        1
    );
    assert!(ui.get_view().summary.contains("2 new copies planned"));
    assert!(ui.get_rows().iter().any(|row| row.name == "02.eml"));

    ui.invoke_start_selection();
    pump(&c, || !c.is_busy());
    let expected = include_bytes!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml");
    assert_eq!(fs::read(&copy_a).unwrap(), expected);
    assert_eq!(fs::read(&copy_b).unwrap(), expected);

    c.stage(vec![root.to_owned()]).unwrap();
    pump(&c, || !c.is_busy());
    assert!(
        ui.get_view()
            .summary
            .contains("2 existing copies to verify")
    );
    assert!(!ui.get_view().summary.contains("new cop"));
    assert!(ui.get_view().can_start);
    c.start_selection();
    pump(&c, || !c.is_busy());
    assert!(ui.get_view().summary.contains("2 already existed"));
}

#[test]
fn changed_sources_are_marked_by_the_single_review_notice_until_create_starts() {
    init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let one = write(root, "01.eml", ATTACHMENT);
    let two = write(root, "02.eml", ATTACHMENT);
    let c = reviewed_controller(root);
    c.stage(vec![one.clone(), two.clone()]).unwrap();
    pump(&c, || !c.is_busy());

    for path in [&one, &two] {
        let input = fs::read_to_string(path)
            .unwrap()
            .replace("report.pdf", "changed.pdf");
        fs::write(path, input).unwrap();
    }
    c.start_selection();
    pump(&c, || !c.is_busy());
    let ui = c.window();
    assert_eq!(
        ui.get_view().banner,
        "2 emails changed after Check, including 01.eml. No copies were written. Review the updated Check, then press Remove Attachments again."
    );
    assert_eq!(
        ui.get_rows()
            .iter()
            .filter(|row| row.status == "Changed after Check")
            .count(),
        2
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);

    c.start_selection();
    pump(&c, || !c.is_busy());
    assert!(ui.get_view().banner.is_empty());
    assert_eq!(
        ui.get_rows()
            .iter()
            .filter(|row| row.status == "Copy saved")
            .count(),
        2
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
}

#[test]
fn preinventory_folder_loss_keeps_check_and_recovers_on_same_recent_choice() {
    init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let mail = write(root, "mail.eml", ATTACHMENT);
    let destination = root.join("destination");
    let offline = root.join("offline");
    fs::create_dir(&destination).unwrap();
    let c = reviewed_controller(root);
    c.stage(vec![mail]).unwrap();
    c.set_destination(Some(destination.clone()));
    pump(&c, || !c.is_busy());
    let checked = c.window().get_rows().row_data(0).unwrap();
    fs::rename(&destination, &offline).unwrap();
    c.start_selection();
    pump(&c, || !c.is_busy());
    let ui = c.window();
    let row = ui.get_rows().row_data(0).unwrap();
    assert_eq!(
        (row.chip1, row.copy_size),
        (checked.chip1, checked.copy_size)
    );
    assert_eq!(
        ui.get_view()
            .banner
            .matches("No copies were written.")
            .count(),
        1
    );
    assert!(ui.get_view().banner.contains("destination"));
    assert_eq!(row.status, "Waiting for save folder");
    assert_eq!(ui.get_view().primary, "Check Again");
    assert!(ui.get_view().can_start);
    assert_eq!(fs::read_dir(&offline).unwrap().count(), 0);

    let report = root.join("check.jsonl");
    c.start_export(report.clone());
    pump(&c, || !c.is_busy());
    assert!(
        fs::read_to_string(report)
            .unwrap()
            .contains("\"check\":true")
    );
    fs::rename(offline, &destination).unwrap();
    let recent = ui.get_recent_destinations().row_data(0).unwrap();
    ui.invoke_recent_destination(recent.key);
    assert!(!ui.get_view().can_start);
    pump(&c, || !c.is_busy());
    assert!(ui.get_view().can_start);
    c.start_selection();
    pump(&c, || !c.is_busy());
    let expected = include_bytes!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml");
    assert_eq!(
        fs::read(destination.join("mail.attachments-removed.eml")).unwrap(),
        expected
    );
}

#[test]
fn reset_guards_unsaved_create_and_stopped_report_bytes() {
    init_no_event_loop();
    for state in [BatchState::Ready, BatchState::Done, BatchState::Stopped] {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path();
        let c = match state {
            BatchState::Ready => ready(root, &["one.eml"]),
            BatchState::Done => done(root, &["one.eml"]),
            BatchState::Stopped => {
                let input = write(root, "one.eml", ATTACHMENT);
                let c = controller(root, |request, control, sink| {
                    run_with(request, control, sink, |event, target| {
                        if let Event::Item(item) = &event
                            && matches!(item.result, eml_core::ItemOutcome::Created(..))
                        {
                            control.request_stop();
                        }
                        target.emit(event)
                    })
                });
                c.stage(vec![input]).unwrap();
                pump(&c, || !c.is_busy());
                c.start_selection();
                pump(&c, || !c.is_busy());
                c
            }
            _ => unreachable!(),
        };
        let ui = c.window();
        select_first(&c);
        let selected = c.selected_original();
        assert_eq!(ui.get_view().state, state);
        c.start_over();
        if state == BatchState::Ready {
            assert!(!ui.get_view().confirm_ingress);
            assert_eq!(ui.get_view().state, BatchState::Empty);
            continue;
        }
        assert!(ui.get_view().confirm_ingress);
        assert!(!ui.get_view().decision_body.contains("run "));
        let list = label(&ui, "Emails");
        assert_eq!(list.accessible_enabled(), Some(false));
        label(&ui, "Save this batch’s report?");
        let row = ui.get_rows().row_data(0).unwrap();
        label(&ui, &row.accessible_label)
            .mock_single_click(slint::platform::PointerEventButton::Left);
        assert_eq!(c.selected_original(), selected);
        ui.invoke_cancel_ingress();
        assert_eq!(label(&ui, "Emails").accessible_enabled(), Some(true));
        assert_eq!(c.selected_original(), selected);
        assert_eq!(ui.get_view().state, state);

        c.start_over();
        let panel = c.capture_export().unwrap();
        c.cancel_export(&panel);
        assert!(ui.get_view().confirm_ingress);
        let impossible = root.join("not-a-directory");
        fs::write(&impossible, b"sentinel").unwrap();
        c.start_export(impossible.join("report.jsonl"));
        pump(&c, || !c.is_busy());
        assert!(ui.get_view().confirm_ingress);
        assert_eq!(c.selected_original(), selected);

        c.open_documents(vec![write(root, "later.eml", PLAIN)]);
        c.tick();
        let notice = ui.get_view().notice;
        assert!(notice.contains("Finish the current report decision"));
        assert_eq!(
            ElementHandle::find_by_accessible_label(&ui, &notice).count(),
            1
        );
        let report = root.join("saved.jsonl");
        c.start_export(report.clone());
        pump(&c, || !c.is_busy());
        assert_eq!(ui.get_view().state, BatchState::Empty);
        let saved = fs::read_to_string(report).unwrap();
        assert!(saved.contains("one.eml") && !saved.contains("later.eml"));
        assert!(saved.contains("\"check\":true"));
        assert_eq!(
            saved.contains("\"kind\":\"create\""),
            state != BatchState::Ready
        );
        assert_eq!(
            saved.contains("\"interrupted\":true"),
            state == BatchState::Stopped
        );
    }
}

#[test]
fn popup_path_rows_fit_and_dispatch_by_pointer_and_keyboard() {
    init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let prefix = root.join("long common folder name ".repeat(7));
    let one = prefix.join("first");
    let two = prefix.join("second");
    fs::create_dir_all(&one).unwrap();
    fs::create_dir_all(&two).unwrap();
    let c = reviewed_controller(root);
    let ui = c.window();
    let mail_a = write(&one, "a.eml", ATTACHMENT);
    let mail_b = write(&two, "b.eml", ATTACHMENT);
    c.stage(vec![mail_a, mail_b]).unwrap();
    c.set_destination(Some(one.clone()));
    c.set_destination(Some(two.clone()));
    c.set_destination(None);
    pump(&c, || !c.is_busy());

    let pointer = slint::platform::PointerEventButton::Left;
    let a = one.to_str().unwrap();
    let b = two.to_str().unwrap();
    let inside_popup = |row: &ElementHandle| {
        use i_slint_core::{
            item_tree::ItemRc,
            window::{PopupWindowLocation, WindowInner},
        };
        let window = WindowInner::from_pub(ui.window());
        let popups = window.active_popups();
        let popup = popups.last().unwrap();
        let PopupWindowLocation::ChildWindow(origin) = popup.location else {
            panic!("Testing popup must be in the window");
        };
        let bounds = ItemRc::new(popup.component.clone(), 0).geometry();
        let pos = row.absolute_position();
        assert!(
            pos.x >= 0. && pos.x + row.size().width <= bounds.size.width + 1.,
            "popup origin {origin:?}, bounds {bounds:?}, row {pos:?} size {:?}",
            row.size()
        );
    };
    label(&ui, "Next to originals").mock_single_click(pointer);
    mock_elapsed_time(Duration::from_millis(1));
    for path in [a, b] {
        inside_popup(&label(&ui, path));
    }
    label(&ui, a).mock_single_click(pointer);
    pump(&c, || !c.is_busy());
    assert_eq!(ui.get_view().destination_full, a);
    label(&ui, a).mock_single_click(pointer);
    mock_elapsed_time(Duration::from_millis(1));
    assert!(
        ui.get_recent_destinations()
            .iter()
            .any(|choice| choice.current && choice.label == a)
    );
    assert!(
        ElementHandle::find_by_accessible_label(&ui, a)
            .any(|element| element.accessible_checked() == Some(true))
    );
    key(&ui, slint::platform::Key::Tab);
    key(&ui, slint::platform::Key::Tab);
    key(&ui, slint::platform::Key::Return);
    pump(&c, || !c.is_busy());
    assert_eq!(ui.get_view().destination_full, b);
    c.set_destination(None);
    pump(&c, || !c.is_busy());
    c.start_selection();
    pump(&c, || !c.is_busy());

    let keys: Vec<_> = ui
        .get_output_roots()
        .iter()
        .map(|choice| choice.key)
        .collect();
    assert_eq!(keys.len(), 2);
    let paths = c.output_roots();
    let revealed = Rc::new(std::cell::RefCell::new(Vec::new()));
    let record = revealed.clone();
    ui.on_reveal_output(move |key| {
        let index = keys.iter().position(|candidate| *candidate == key).unwrap();
        record.borrow_mut().push(paths[index].clone());
    });
    ui.invoke_show_output();
    mock_elapsed_time(Duration::from_millis(1));
    for path in [a, b] {
        inside_popup(&label(&ui, path));
    }
    label(&ui, b).mock_single_click(pointer);
    assert_eq!(revealed.borrow().as_slice(), std::slice::from_ref(&two));
    ui.invoke_show_output();
    mock_elapsed_time(Duration::from_millis(1));
    key(&ui, slint::platform::Key::Tab);
    key(&ui, slint::platform::Key::Return);
    assert_eq!(&*revealed.borrow(), &[two, one]);
}

#[test]
fn malformed_check_explains_the_refusal_and_keeps_technical_detail() {
    init_no_event_loop();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let input =
        include_bytes!("../../../../tests/contract/mime/inputs/18-incomplete-multipart.eml");
    let source = write(root, "attachments.eml", input);
    let c = reviewed_controller(root);
    c.stage(vec![source.clone()]).unwrap();
    pump(&c, || !c.is_busy());
    select_first(&c);
    assert_eq!(
        c.window().get_detail().sentence,
        "This email’s structure is damaged or incomplete. No copy will be made."
    );
    let detailed = c.clipboard_text().unwrap();
    assert!(detailed.contains("MALFORMED"));
    assert!(!c.window().get_view().can_start);
    assert_eq!(fs::read(source).unwrap(), input);
    assert!(!root.join("attachments.attachments-removed.eml").exists());
}
