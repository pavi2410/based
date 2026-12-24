//! Connection form: a field that can't be used stops the attempt and says why.

use based_desktop::widgets::set_field;
use based_desktop::workspace::panels::connection_wizard::{ConnectionWizardPanel, WizardStatus};
use based_desktop::workspace::wizard_logic::WizardField;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, Focusable, TestAppContext};

use crate::common::{open_workspace, settle};

/// Open the form for the engine whose tile is `pick`.
fn open_form(
    pick: &'static str,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<ConnectionWizardPanel>) {
    let (win, ws) = open_workspace(cx);
    cx.update_window(win, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open_connection_picker_tab(window, cx));
    })
    .unwrap();
    settle(cx);
    click(win, pick, cx);
    let panel = ws.read_with(cx, |ws, cx| {
        ws.tab_manager()
            .read(cx)
            .tabs
            .iter()
            .find_map(|t| t.downcast::<ConnectionWizardPanel>())
            .expect("wizard tab")
    });
    (win, panel)
}

fn click(win: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(win, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    settle(cx);
}

fn error(
    panel: &Entity<ConnectionWizardPanel>,
    field: WizardField,
    cx: &mut TestAppContext,
) -> Option<&'static str> {
    panel.read_with(cx, |p, _| p.field_error(field))
}

#[gpui_kit::test]
fn a_bad_port_stops_the_test_until_it_is_fixed(cx: &mut TestAppContext) {
    let (win, panel) = open_form("pick-PostgreSQL", cx);
    let port = panel.read_with(cx, |p, _| p.input(WizardField::Port).clone());
    cx.update_window(win, |_, window, cx| set_field(&port, "54x2", window, cx))
        .unwrap();
    for button in ["wizard-test", "wizard-save", "wizard-connect"] {
        click(win, button, cx);
        assert!(
            error(&panel, WizardField::Port, cx).is_some(),
            "{button} went ahead with a port nobody typed"
        );
        assert_eq!(error(&panel, WizardField::Host, cx), None);
    }

    cx.update_window(win, |_, window, cx| {
        set_field(&port, "", window, cx);
        port.focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
        window.input("6543", cx);
    })
    .unwrap();
    settle(cx);
    assert_eq!(error(&panel, WizardField::Port, cx), None);
    panel.read_with(cx, |p, cx| {
        assert!(matches!(p.status(), WizardStatus::Idle));
        assert!(p.config(cx).is_ok());
    });
}

#[gpui_kit::test]
fn a_sqlite_connection_needs_a_file(cx: &mut TestAppContext) {
    let (win, panel) = open_form("pick-SQLite", cx);
    assert_eq!(
        error(&panel, WizardField::SqlitePath, cx),
        None,
        "untouched"
    );
    click(win, "wizard-connect", cx);
    assert!(error(&panel, WizardField::SqlitePath, cx).is_some());
}
