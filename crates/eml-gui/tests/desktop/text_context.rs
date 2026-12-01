//! Focus and menu transitions through Slint's testing backend.
use super::*;
use slint::{
    LogicalPosition,
    platform::{PointerEventButton, WindowEvent},
};

slint::slint! {
    #[edition = "1.19"]
    export component TextContextWindow inherits Window {
        width: 360px;
        height: 160px;
        in property <bool> editor-visible: true;
        callback focus-editor();
        focus-editor => { editor.focus(); }
        editor := TextInput {
            x: 10px;
            y: 10px;
            width: 120px;
            height: 28px;
            visible: root.editor-visible;
        }
        ContextMenuArea {
            x: 180px;
            y: 10px;
            width: 120px;
            height: 60px;
            Menu {
                MenuItem { title: "Command"; }
            }
        }
    }
}

#[test]
fn text_commands_follow_focus_visibility_and_the_real_menu_lifetime() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = TextContextWindow::new().unwrap();
    ui.show().unwrap();
    let window = ui.window();
    let inner = WindowInner::from_pub(window);
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    ui.invoke_focus_editor();
    let editor = inner.focus_item.borrow().upgrade().unwrap();
    let text_input = editor.clone().downcast::<TextInput>().unwrap();
    let context = TextContext::default();
    assert!(context.update(window));

    window.dispatch_event(WindowEvent::WindowActiveChanged(false));
    assert!(
        inner
            .focus_item
            .borrow()
            .upgrade()
            .is_some_and(|item| item == editor)
    );
    assert!(editor.is_visible());
    assert!(!text_input.as_pin_ref().has_focus());
    assert!(!with_focused_text(window, |_, _| true));
    assert!(!context.update(window));
    assert!(context.0.borrow().upgrade().is_none());

    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    assert!(context.update(window));
    let position = LogicalPosition::new(220., 35.);
    let button = PointerEventButton::Right;
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
    let has_menu = || {
        inner
            .active_popups()
            .iter()
            .any(|popup| matches!(popup.window_kind, WindowKind::Menu))
    };
    assert!(has_menu());
    assert!(!text_input.as_pin_ref().has_focus());
    assert!(context.update(window));
    assert!(
        context
            .0
            .borrow()
            .upgrade()
            .is_some_and(|item| item == editor)
    );

    ui.set_editor_visible(false);
    assert!(has_menu());
    assert!(!editor.is_visible());
    assert!(!context.update(window));
    assert!(context.0.borrow().upgrade().is_none());
}
