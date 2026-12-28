//! What a second launch hands to the running copy, through the real lock and socket.

use std::fs;
use std::path::Path;
use std::time::Duration;

use based_desktop::app::instance::Requests;
use based_desktop::app::open_file::open_queued;
use based_desktop::connection::live_connection_count;
use based_desktop::workspace::Workspaces;
use based_instance::{Instance, Launch, Request, launch};
use futures::channel::mpsc;
use gpui_kit::{Task, TestAppContext, VisualTestContext};
use tempfile::TempDir;

use crate::common::{
    init_app, no_project_env, open_window, open_workspace, seed_sqlite, wait_until,
};

const PATIENCE: Duration = Duration::from_secs(20);

/// The app as `run()` sets it up, over a profile of its own.
struct Running {
    profile: TempDir,
    _claim: Instance,
}

impl Running {
    fn start(cx: &mut TestAppContext) -> Self {
        let profile = tempfile::tempdir().unwrap();
        let mut claim = Some(first(profile.path()));
        let requests = Requests::listen(&mut claim);
        let (files, queue) = mpsc::unbounded();
        cx.update(|cx| {
            requests.serve(Task::ready(()), files, cx);
            open_queued(Task::ready(()), queue, cx);
        });
        Self {
            profile,
            _claim: claim.expect("listening"),
        }
    }

    fn launch_again(&self, request: &Request) {
        let second = launch(self.profile.path(), request, PATIENCE).unwrap();
        assert!(matches!(second, Launch::HandedOff));
    }
}

fn first(profile: &Path) -> Instance {
    match launch(profile, &Request::Focus, PATIENCE).unwrap() {
        Launch::First(instance) => instance,
        _ => panic!("the profile is in use"),
    }
}

fn windows(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| Workspaces::all(cx).len())
}

fn has_project(root: &Path, cx: &mut TestAppContext) -> bool {
    cx.update(|cx| Workspaces::window_with_project(root, cx).is_some())
}

#[gpui_kit::test]
fn a_file_opens_in_the_running_copy(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("northwind.db");
    seed_sqlite(&db, &["CREATE TABLE t (x INTEGER)"]);
    let (_win, ws) = open_workspace(cx);
    let running = Running::start(cx);

    running.launch_again(&Request::OpenFiles(vec![db.into()]));
    let registry = ws.read_with(cx, |ws, _| ws.registry().clone());
    wait_until(cx, |cx| {
        cx.update(|cx| live_connection_count(&registry, cx)) == 1
    });
    assert_eq!(windows(cx), 1);
}

#[gpui_kit::test]
fn a_launch_in_a_project_folder_opens_it_once(cx: &mut TestAppContext) {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir_all(project.path().join(".based")).unwrap();
    let env = no_project_env();
    init_app(cx, &env.personal_root);
    let _ = open_window(cx, env);
    let running = Running::start(cx);

    // The second comes before the first has its window.
    let request = Request::OpenProject(project.path().into());
    running.launch_again(&request);
    running.launch_again(&request);
    wait_until(cx, |cx| has_project(project.path(), cx));
    cx.run_until_parked();
    assert_eq!(windows(cx), 2);
}

#[gpui_kit::test]
fn a_launch_with_nothing_to_open_brings_the_window_forward(cx: &mut TestAppContext) {
    let (win, _ws) = open_workspace(cx);
    let running = Running::start(cx);
    VisualTestContext::from_window(win, cx).deactivate_window();
    assert_eq!(cx.update(|cx| cx.active_window()), None);

    running.launch_again(&Request::Focus);
    wait_until(cx, |cx| cx.update(|cx| cx.active_window()) == Some(win));
    assert_eq!(windows(cx), 1);
}

/// A socket's path is limited to about 100 bytes.
#[test]
#[cfg(unix)]
fn a_copy_that_cannot_listen_does_not_keep_others_from_starting() {
    let profile = tempfile::tempdir().unwrap();
    let dir = profile.path().join("long".repeat(30));
    let mut claim = Some(first(&dir));
    let _requests = Requests::listen(&mut claim);
    assert!(claim.is_none());
    first(&dir);
}
