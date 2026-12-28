//! Open a `.based/` project from the GUI — in this window or a new one.

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    ActiveTheme, WindowExt,
    button::{Button, ButtonVariants},
    dialog::{DialogAction, DialogClose, DialogFooter},
};
use gpui_kit::{App, Entity, SharedString, Task, Window, prelude::*};

use crate::app::paths::AppPaths;
use crate::app::prefs;
use crate::app::{launch, quit};
use crate::connection::registry::ConnectionRegistry;
use crate::connection::{live_connection_count, live_project_connection_count};
use crate::project::ProjectState;
use crate::project::discovery::resolve_project_root;
use crate::project::reload::reload_from_disk;
use crate::workspace::Workspaces;
use crate::workspace::notify;
use crate::workspace::tabs::CloseScope;
use crate::workspace::{QueuedDialog, Workspace};

use super::pick;

/// After folder pick: open in the current window (may confirm when connections/tabs are dirty).
pub fn prompt_open_project_in_window(cx: &mut App) {
    spawn_pick_and_then(cx, ProjectOpenMode::InWindow);
}

/// After folder pick: open the project in a new window.
pub fn prompt_open_project_in_new_window(cx: &mut App) {
    spawn_pick_and_then(cx, ProjectOpenMode::NewWindow);
}

/// Unload the current `.based/` project in this window.
pub fn request_close_project_in_window(cx: &mut App) {
    if !has_open_project(cx) {
        return;
    }
    let Some(ws) = Workspaces::active(cx) else {
        return;
    };
    // Always queue onto the next render. Popup-menu / palette clicks often have
    // no `active_window()`, so completing here would silently no-op when there
    // are no live connections (the path that skips the confirm dialog).
    let Some(from) = Workspaces::active_project(cx)
        .and_then(ProjectState::root)
        .map(Path::to_path_buf)
    else {
        return;
    };
    ws.update(cx, |workspace, cx| {
        workspace.queue_dialog(QueuedDialog::CloseProject { from });
        cx.notify();
    });
}

pub fn has_open_project(cx: &App) -> bool {
    Workspaces::active_project(cx).is_some_and(ProjectState::is_open)
}

#[derive(Clone, Copy)]
enum ProjectOpenMode {
    InWindow,
    NewWindow,
}

fn spawn_pick_and_then(cx: &mut App, mode: ProjectOpenMode) {
    cx.spawn(async move |cx| {
        let picked = pick::pick_project_folder(cx).await;
        cx.update(|cx| {
            let Some(picked) = picked else {
                return;
            };
            let Some(root) = resolve_project_root(&picked, &AppPaths::get(cx).personal_root) else {
                notify::push_error(
                    cx,
                    "Open Project",
                    "Selected folder is not a Based project (no .based/ directory found).",
                );
                return;
            };
            match mode {
                ProjectOpenMode::InWindow => request_open_project_in_window(root, cx),
                ProjectOpenMode::NewWindow => open_project_in_new_window(root, cx),
            }
        });
    })
    .detach();
}

/// Validate and queue or complete an in-place project switch.
pub fn request_open_project_in_window(root: PathBuf, cx: &mut App) {
    let Some(ws) = Workspaces::active(cx) else {
        return;
    };
    if is_same_project(&root, cx) {
        return;
    }
    // One window per project: switch to the window that has it.
    if let Some(window) = Workspaces::window_with_project(&root, cx) {
        launch::activate_window(window, cx);
        return;
    }
    if switch_needs_confirm(&ws, cx) {
        let from = Workspaces::active_project(cx)
            .and_then(ProjectState::root)
            .map(Path::to_path_buf);
        ws.update(cx, |workspace, cx| {
            workspace.queue_dialog(QueuedDialog::SwitchProject { from, to: root });
            cx.notify();
        });
        return;
    }
    let Some(handle) = cx.active_window() else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        complete_project_switch_in_window(root, window, cx);
    });
}

/// Show `root` in a window of its own (this process), or focus the window that
/// already has it.
pub fn open_project_in_new_window(root: PathBuf, cx: &mut App) {
    show_project_window(root, cx).detach();
}

/// Like [`open_project_in_new_window`]. Done once the window is up.
pub fn show_project_window(root: PathBuf, cx: &mut App) -> Task<()> {
    prefs::record_opened_project(root.clone(), cx);
    let opening = launch::open_project_window(root, cx);
    cx.spawn(async move |cx| {
        if let Err(e) = opening.await {
            cx.update(|cx| {
                notify::push_error(
                    cx,
                    "Open Project",
                    format!("Could not open a window: {e:#}"),
                );
            });
        }
    })
}

/// Show a queued project-switch dialog during render (mirrors quit flow).
/// Returns `false` to stay queued (another dialog is open).
pub fn show_queued_switch(
    workspace: &mut Workspace,
    root: PathBuf,
    window: &mut Window,
    cx: &mut gpui_kit::Context<Workspace>,
) -> bool {
    if window.has_active_dialog(cx) {
        return false;
    }
    let dirty = workspace.has_dirty_tabs(cx);
    show_switch_project_dialog(root, workspace.registry().clone(), dirty, window, cx);
    true
}

/// Show a queued Close Project dialog during render (mirrors switch flow).
/// Returns `false` to stay queued (another dialog is open).
pub fn show_queued_close(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut gpui_kit::Context<Workspace>,
) -> bool {
    if window.has_active_dialog(cx) {
        return false;
    }
    let dirty = workspace.has_dirty_project_tabs(cx);
    let live = live_project_connection_count(workspace.registry(), cx);
    match pending_close_kind(live, dirty) {
        // This runs inside Workspace::render. Do not Entity::read/update Workspace
        // here — GPUI panics with "cannot read Workspace while it is already being updated".
        PendingCloseKind::Immediate => close_project_in_workspace(workspace, window, cx),
        PendingCloseKind::Dialog => {
            show_close_project_dialog(workspace.registry().clone(), dirty, window, cx);
        }
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingCloseKind {
    Immediate,
    Dialog,
}

fn pending_close_kind(live: usize, dirty: bool) -> PendingCloseKind {
    if live > 0 || dirty {
        PendingCloseKind::Dialog
    } else {
        PendingCloseKind::Immediate
    }
}

fn project_teardown_description(
    empty: &str,
    verb_ing: &str,
    live: usize,
    dirty: bool,
) -> SharedString {
    match (live, dirty) {
        (0, false) => empty.into(),
        (1, false) => format!("You have 1 live connection. {verb_ing} will disconnect it.").into(),
        (n, false) => {
            format!("You have {n} live connections. {verb_ing} will disconnect them all.").into()
        }
        (0, true) => format!("You have unsaved query tabs. {verb_ing} will close them.").into(),
        (1, true) => format!(
            "You have 1 live connection and unsaved query tabs. {verb_ing} will disconnect and close them."
        )
        .into(),
        (n, true) => format!(
            "You have {n} live connections and unsaved query tabs. {verb_ing} will disconnect and close them."
        )
        .into(),
    }
}

fn show_switch_project_dialog(
    root: PathBuf,
    registry: Entity<ConnectionRegistry>,
    dirty: bool,
    window: &mut Window,
    cx: &mut gpui_kit::Context<Workspace>,
) {
    let live = live_connection_count(&registry, cx);
    let description =
        project_teardown_description("Switch to another project?", "Switching", live, dirty);
    let root_for_ok = root.clone();

    window.open_alert_dialog(cx, move |alert, _window, cx| {
        let switch_btn = Button::new("switch-project-confirm")
            .label("Switch")
            .primary()
            .bg(cx.theme().red)
            .border_color(cx.theme().red)
            .text_color(cx.theme().primary_foreground);
        alert
            .title("Switch project?")
            .description(description.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .child(Button::new("switch-cancel").outline().label("Cancel")),
                    )
                    .child(DialogAction::new().child(switch_btn)),
            )
            .on_ok({
                let root = root_for_ok.clone();
                move |_, window, cx| {
                    complete_project_switch_in_window(root.clone(), window, cx);
                    true
                }
            })
            .on_cancel(|_, _, _| true)
    });
}

fn show_close_project_dialog(
    registry: Entity<ConnectionRegistry>,
    dirty: bool,
    window: &mut Window,
    cx: &mut gpui_kit::Context<Workspace>,
) {
    let live = live_project_connection_count(&registry, cx);
    let description =
        project_teardown_description("Close the current project?", "Closing", live, dirty);

    window.open_alert_dialog(cx, move |alert, _window, cx| {
        let close_btn = Button::new("close-project-confirm")
            .label("Close")
            .primary()
            .bg(cx.theme().red)
            .border_color(cx.theme().red)
            .text_color(cx.theme().primary_foreground);
        alert
            .title("Close project?")
            .description(description.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("close-project-cancel")
                                .outline()
                                .label("Cancel"),
                        ),
                    )
                    .child(DialogAction::new().child(close_btn)),
            )
            .on_ok(|_, window, cx| {
                complete_close_project_in_window(window, cx);
                true
            })
            .on_cancel(|_, _, _| true)
    });
}

/// Disconnect live connections, reset tabs, bind the new project.
pub fn complete_project_switch_in_window(root: PathBuf, window: &mut Window, cx: &mut App) {
    let Some(ws) = Workspaces::for_window(window, cx) else {
        return;
    };
    if ws.read(cx).project_dir(cx).as_deref() == Some(root.as_path()) {
        return;
    }
    // Load the new project before tearing anything down, so a project that
    // can't be read leaves the window as it was.
    let project = ProjectState::open(root.clone());
    if project.context().is_none() {
        notify::push_error(cx, "Open Project", "Failed to load the project's manifest.");
        return;
    }

    let registry = ws.read(cx).registry().clone();
    quit::disconnect_all(&registry, cx);
    if live_connection_count(&registry, cx) > 0 {
        notify::push_error(
            cx,
            "Switch project",
            "Could not disconnect all connections. Project was not changed.",
        );
        return;
    }

    ws.update(cx, |workspace, cx| {
        workspace.begin_project_change(cx);
        workspace.force_close_tabs(CloseScope::All, window, cx);
        workspace.sync_tab_manager_from_dock(cx);
    });

    bind_project(project, &registry, cx);
    prefs::record_opened_project(root.clone(), cx);

    ws.update(cx, |workspace, cx| {
        workspace.apply_opened_project(root, cx);
    });
    cx.refresh_windows();
}

/// Disconnect live connections, reset tabs, and unbind the current project.
///
/// Dialog callbacks use this. Idle close from render must call
/// [`close_project_in_workspace`] instead — this re-enters the Workspace entity.
pub fn complete_close_project_in_window(window: &mut Window, cx: &mut App) {
    let Some(ws) = Workspaces::for_window(window, cx) else {
        return;
    };
    ws.update(cx, |workspace, cx| {
        close_project_in_workspace(workspace, window, cx);
    });
}

fn close_project_in_workspace(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut gpui_kit::Context<Workspace>,
) {
    if workspace.project_dir(cx).is_none() {
        return;
    }

    let registry = workspace.registry().clone();
    quit::disconnect_project_owned(&registry, cx);
    if live_project_connection_count(&registry, cx) > 0 {
        notify::push_error(
            cx,
            "Close project",
            "Could not disconnect project connections. Project was not closed.",
        );
        return;
    }

    workspace.begin_project_change(cx);
    workspace.force_close_tabs(CloseScope::Project, window, cx);
    workspace.sync_tab_manager_from_dock(cx);
    unbind_project(&registry, cx);
    prefs::clear_last_opened_project(cx);
    workspace.apply_closed_project(cx);
    cx.refresh_windows();
}

/// Make `project` (already loaded) the one open in `registry`'s window.
fn bind_project(project: ProjectState, registry: &Entity<ConnectionRegistry>, cx: &mut App) {
    let Some(window) = Workspaces::window_with_registry(registry, cx) else {
        return;
    };
    Workspaces::update_project(window, cx, |p| *p = project);
    reload_from_disk(window, cx);
}

fn unbind_project(registry: &Entity<ConnectionRegistry>, cx: &mut App) {
    if let Some(window) = Workspaces::window_with_registry(registry, cx) {
        Workspaces::update_project(window, cx, |p| *p = ProjectState::none());
    }
    registry.update(cx, |reg, cx| {
        reg.remove_project_owned(cx);
    });
}

fn is_same_project(root: &Path, cx: &App) -> bool {
    Workspaces::active_project(cx).and_then(ProjectState::root) == Some(root)
}

fn switch_needs_confirm(ws: &Entity<Workspace>, cx: &App) -> bool {
    let registry = ws.read(cx).registry();
    if live_connection_count(registry, cx) > 0 {
        return true;
    }
    ws.read(cx).has_dirty_tabs(cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::ConnectionId;

    #[test]
    fn idle_close_skips_confirm_dialog() {
        // Immediate close is dispatched from Workspace::render; it must complete
        // via close_project_in_workspace (&mut Workspace), not Entity::read.
        assert_eq!(pending_close_kind(0, false), PendingCloseKind::Immediate);
    }

    #[test]
    fn close_with_live_connection_uses_confirm_dialog() {
        assert_eq!(pending_close_kind(1, false), PendingCloseKind::Dialog);
    }

    #[test]
    fn workspace_local_live_connections_do_not_confirm_close() {
        assert_eq!(
            pending_close_kind(
                project_owned_live_count(&[("ws-template:abc", true)]),
                false
            ),
            PendingCloseKind::Immediate
        );
    }

    #[test]
    fn mixed_live_connections_confirm_only_for_project_owned() {
        assert_eq!(
            project_owned_live_count(&[("ws-template:abc", true), ("local/northwind", true),]),
            1
        );
    }

    #[test]
    fn close_description_when_idle() {
        assert_eq!(
            project_teardown_description("Close the current project?", "Closing", 0, false)
                .as_ref(),
            "Close the current project?"
        );
    }

    #[test]
    fn close_description_with_live_connections_and_dirty_tabs() {
        assert_eq!(
            project_teardown_description("Close the current project?", "Closing", 2, true).as_ref(),
            "You have 2 live connections and unsaved query tabs. Closing will disconnect and close them."
        );
    }

    fn project_owned_live_count(rows: &[(&str, bool)]) -> usize {
        rows.iter()
            .filter(|(id, live)| *live && !ConnectionId::parse(id).is_workspace_local())
            .count()
    }
}
