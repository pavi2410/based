//! Opening a SQLite file from outside the app (`based file.db`, a double-click, a drop).

use std::fs;
use std::path::Path;

use based_desktop::app::open_file::{open_files, open_queued};
use based_desktop::connection::live_connection_count;
use based_desktop::workspace::chrome::left_pane::LeftPane;
use based_desktop::workspace::tabs::{SessionSnapshot, SessionTab};
use based_desktop::workspace::{Workspace, Workspaces};
use futures::channel::mpsc;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, ExternalPaths, FileDropEvent, InputEvent as _, Task,
    TestAppContext, point, px,
};

use crate::common::{
    connect_sqlite_and_open, info, init_app, no_project_env, open_window, open_workspace,
    saved_specs, seed_sqlite, settle, store_session, wait_until,
};

/// Open `path` and draw every window, so queued tabs open.
fn open(path: &Path, cx: &mut TestAppContext) {
    open_all(&[path], cx);
}

fn open_all(paths: &[&Path], cx: &mut TestAppContext) {
    let opening = cx.update(|cx| open_files(paths.iter().map(|p| p.to_path_buf()).collect(), cx));
    cx.foreground_executor().block_test(opening);
    settle(cx);
    for win in cx.update(|cx| cx.windows()) {
        cx.update_window(win, |_, window, cx| window.render_frame(cx))
            .unwrap();
        settle(cx);
    }
}

fn live(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> usize {
    let registry = ws.read_with(cx, |ws, _| ws.registry().clone());
    cx.update(|cx| live_connection_count(&registry, cx))
}

/// Whether an error dialog is up: a native one, or on Linux Based's own.
fn has_error(win: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    if cfg!(target_os = "linux") {
        cx.update_window(win, |_, window, cx| window.has_active_dialog(cx))
            .unwrap()
    } else {
        cx.has_pending_prompt()
    }
}

/// The connection label of the active tab.
fn active_label(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> Option<String> {
    ws.read_with(cx, |ws, cx| {
        let tabs = ws.tab_manager().read(cx);
        let id = tabs.active_tab()?.spec.conn_id()?.clone();
        let entry = ws.registry().read(cx).get(&id, cx)?.read(cx);
        Some(entry.label.clone())
    })
}

/// The label of the connection the sidebar shows.
fn sidebar_label(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> Option<String> {
    ws.read_with(cx, |ws, cx| {
        let entry = ws
            .connection_tree()
            .read(cx)
            .selected_connection_entry(cx)?;
        Some(entry.read(cx).label.clone())
    })
}

fn tab_count(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> usize {
    ws.read_with(cx, |ws, cx| ws.tab_manager().read(cx).tabs.len())
}

#[gpui_kit::test]
fn a_file_opens_connected_with_a_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("northwind.sqlite3");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (win, ws) = open_workspace(cx);

    open(&db, cx);
    assert_eq!(live(&ws, cx), 1);
    assert_eq!(active_label(&ws, cx).as_deref(), Some("northwind"));
    assert!(!has_error(win, cx));
}

#[gpui_kit::test]
fn a_file_opens_while_the_connection_list_is_hidden(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("northwind.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (_win, ws) = open_workspace(cx);
    ws.update(cx, |ws, cx| ws.toggle_left_pane(LeftPane::Workspace, cx));

    open(&db, cx);
    assert_eq!(active_label(&ws, cx).as_deref(), Some("northwind"));
}

#[gpui_kit::test]
fn a_file_opens_in_front_of_restored_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (saved, db) = (dir.path().join("saved.db"), dir.path().join("new.db"));
    seed_sqlite(&saved, &["CREATE TABLE t (x INTEGER)"]);
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let env = no_project_env();
    init_app(cx, &env.personal_root);
    let session = SessionSnapshot {
        tabs: vec![SessionTab::new(info("restored"))],
        active: Some(0),
        ..Default::default()
    };
    store_session(cx, &session);
    let (_win, ws) = open_window(cx, env);

    open(&db, cx);
    assert_eq!(active_label(&ws, cx).as_deref(), Some("new"));
}

#[gpui_kit::test]
fn the_same_file_opens_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (_win, ws) = open_workspace(cx);

    open(&db, cx);
    let tabs = tab_count(&ws, cx);
    // The same file by another name.
    open(&dir.path().join(".").join("a.db"), cx);
    assert_eq!(live(&ws, cx), 1);
    assert_eq!(tab_count(&ws, cx), tabs);
}

#[gpui_kit::test]
fn the_same_file_twice_before_a_redraw_opens_one_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (_win, ws) = open_workspace(cx);

    for _ in 0..2 {
        let opening = cx.update(|cx| open_files(vec![db.clone()], cx));
        cx.foreground_executor().block_test(opening);
    }
    open(&db, cx);
    let of_file = ws.read_with(cx, |ws, cx| {
        let tabs = ws.tab_manager().read(cx);
        tabs.tabs
            .iter()
            .filter(|t| t.spec.conn_id().is_some())
            .count()
    });
    assert_eq!(of_file, 1);
}

#[gpui_kit::test]
fn a_file_already_connected_is_brought_to_the_front(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.db"), dir.path().join("b.db"));
    seed_sqlite(&a, &["CREATE TABLE t (x INTEGER)"]);
    seed_sqlite(&b, &["CREATE TABLE t (x INTEGER)"]);
    let (_win, ws) = open_workspace(cx);
    connect_sqlite_and_open(cx, &ws, "saved-a", &a);
    open(&b, cx);
    assert_eq!(active_label(&ws, cx).as_deref(), Some("b"));

    open(&a, cx);
    assert_eq!(active_label(&ws, cx).as_deref(), Some("saved-a"));
    assert_eq!(sidebar_label(&ws, cx).as_deref(), Some("saved-a"));
    assert_eq!(live(&ws, cx), 2);
}

#[gpui_kit::test]
fn reopening_a_file_after_a_restart_reuses_its_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (win, ws) = open_workspace(cx);
    open(&db, cx);
    let tabs = tab_count(&ws, cx);
    wait_until(cx, |cx| {
        saved_specs(cx).iter().any(|s| s.conn_id().is_some())
    });
    cx.update_window(win, |_, window, _| window.remove_window())
        .unwrap();
    drop(ws);
    settle(cx);
    cx.update(|cx| Workspaces::unregister(win.window_id(), cx));

    let (_win, ws) = open_window(cx, no_project_env());
    open(&db, cx);
    assert_eq!(active_label(&ws, cx).as_deref(), Some("a"));
    ws.update(cx, |ws, cx| ws.flush_session(cx));
    let of_file = saved_specs(cx)
        .iter()
        .filter(|s| s.conn_id().is_some())
        .count();
    assert_eq!(of_file, 1, "tabs don't pile up, launch after launch");
    assert!(tab_count(&ws, cx) <= tabs + 1, "Home may stay beside it");
}

#[gpui_kit::test]
fn a_missing_file_is_an_error_and_is_not_created(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("typo.db");
    let (win, ws) = open_workspace(cx);

    open(&db, cx);
    assert!(has_error(win, cx));
    assert_eq!(live(&ws, cx), 0);
    assert!(!db.exists());
}

#[gpui_kit::test]
fn a_file_that_is_not_sqlite_is_an_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("notes.db");
    fs::write(&text, "just some text, not a database").unwrap();
    let (win, ws) = open_workspace(cx);

    open(&text, cx);
    assert!(has_error(win, cx));
    assert_eq!(live(&ws, cx), 0);
}

#[gpui_kit::test]
fn queued_files_open_as_they_arrive(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.db"), dir.path().join("b.db"));
    seed_sqlite(&a, &["CREATE TABLE t (x INTEGER)"]);
    seed_sqlite(&b, &["CREATE TABLE t (x INTEGER)"]);
    let (_win, ws) = open_workspace(cx);
    let (files, queue) = mpsc::unbounded();
    files.unbounded_send(a).unwrap();
    cx.update(|cx| open_queued(Task::ready(()), queue, cx));
    wait_until(cx, |cx| live(&ws, cx) == 1);

    files.unbounded_send(b).unwrap();
    wait_until(cx, |cx| live(&ws, cx) == 2);
}

#[gpui_kit::test]
fn files_that_fail_together_share_one_dialog(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("good.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (win, ws) = open_workspace(cx);

    open_all(
        &[&dir.path().join("a.db"), &db, &dir.path().join("b.db")],
        cx,
    );
    assert_eq!(live(&ws, cx), 1, "the good file still opens");
    assert!(has_error(win, cx));
    if !cfg!(target_os = "linux") {
        let (title, detail) = cx.pending_prompt().unwrap();
        assert_eq!(title, "Couldn't open 2 files");
        assert!(detail.contains("a.db") && detail.contains("b.db"));
        cx.simulate_prompt_answer("OK");
        assert!(!cx.has_pending_prompt());
    }
}

/// Drag `paths` in from the file manager and let go in the middle of `win`.
fn drop_files(win: AnyWindowHandle, paths: &[&Path], cx: &mut TestAppContext) {
    let position = point(px(400.), px(300.));
    let paths = ExternalPaths(paths.iter().map(|p| p.to_path_buf()).collect());
    for event in [
        FileDropEvent::Entered { position, paths },
        FileDropEvent::Pending { position },
        FileDropEvent::Submit { position },
    ] {
        cx.update_window(win, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_event(event.to_platform_input(), cx);
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn dropped_files_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.db"), dir.path().join("b.db"));
    seed_sqlite(&a, &["CREATE TABLE t (x INTEGER)"]);
    seed_sqlite(&b, &["CREATE TABLE t (x INTEGER)"]);
    let (win, ws) = open_workspace(cx);

    drop_files(win, &[&a, &b], cx);
    wait_until(cx, |cx| live(&ws, cx) == 2);
    assert!(!has_error(win, cx));
}

#[gpui_kit::test]
fn a_dropped_file_opens_in_the_window_under_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (back, behind) = open_workspace(cx);
    let (front, active) = open_window(cx, no_project_env());
    cx.update_window(front, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);

    drop_files(back, &[&db], cx);
    wait_until(cx, |cx| live(&behind, cx) == 1);
    assert_eq!(live(&active, cx), 0);
}

#[gpui_kit::test]
fn a_dropped_folder_is_an_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (win, ws) = open_workspace(cx);

    drop_files(win, &[dir.path()], cx);
    wait_until(cx, |cx| has_error(win, cx));
    assert_eq!(live(&ws, cx), 0);
}
