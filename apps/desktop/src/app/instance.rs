//! One running copy per profile. A second launch hands its files or project to
//! the first and exits, because two processes would overwrite each other's saved
//! session (open tabs and unsaved query text).
//!
//! macOS does this itself, so there it is off.

use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{self, PathBuf};
use std::time::Duration;

use based_instance::{Instance, Launch, Request};
use based_storage::default_db_path;
use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui_kit::{App, Task};
use rfd::{MessageDialog, MessageLevel};

use super::launch::activate_window;
use super::paths::AppPaths;
use crate::project::discovery::launch_project_root;
use crate::project::open::show_project_window;
use crate::workspace::Workspaces;

/// Passed to the new process by a copy that restarts itself: wait for it to
/// exit instead of handing over to it.
pub const RELAUNCHED: &str = "--relaunched";

/// How long to wait for a copy that is starting or quitting.
const PATIENCE: Duration = Duration::from_secs(10);

/// Turns this on in a macOS debug build, to work on it there.
const TRY_ON_MACOS: &str = "BASED_SINGLE_INSTANCE";

/// What this process should do.
pub enum Startup {
    /// Start the app, and keep the claim (if there is one) while it runs.
    Run(Option<Instance>),
    /// Another copy is running.
    Exit,
}

/// Claim the profile, or hand `files` to the copy that has it.
pub fn start(files: &[PathBuf]) -> Startup {
    if !is_enabled() {
        return Startup::Run(None);
    }
    match claim(files) {
        Ok(Launch::First(instance)) => Startup::Run(Some(instance)),
        Ok(Launch::HandedOff) => {
            log::info!("handed over to the copy that is already running");
            Startup::Exit
        }
        Ok(Launch::NoAnswer) => {
            log::error!("another copy is running but does not respond");
            // Starting anyway could lose the other copy's unsaved query text.
            MessageDialog::new()
                .set_level(MessageLevel::Error)
                .set_title("Based is already running")
                .set_description("It is not responding. Quit it, then open Based again.")
                .show();
            Startup::Exit
        }
        Err(err) => {
            log::warn!("can't tell whether another copy is running: {err}");
            Startup::Run(None)
        }
    }
}

fn is_enabled() -> bool {
    !cfg!(target_os = "macos") || (cfg!(debug_assertions) && env::var_os(TRY_ON_MACOS).is_some())
}

fn claim(files: &[PathBuf]) -> io::Result<Launch> {
    // Next to the database the copies would fight over, so that a throwaway
    // profile is separate from the real one.
    let dir = default_db_path().with_file_name("instance");
    if env::args_os().any(|arg| arg == RELAUNCHED)
        && let Some(instance) = based_instance::take_over(&dir, PATIENCE)?
    {
        return Ok(Launch::First(instance));
    }
    let project = launch_project_root(&AppPaths::from_env());
    based_instance::launch(&dir, &request(files, project), PATIENCE)
}

fn request(files: &[PathBuf], project: Option<PathBuf>) -> Request {
    if !files.is_empty() {
        return Request::OpenFiles(files.iter().map(OsString::from).collect());
    }
    match project {
        // The running copy has its own current folder.
        Some(root) => Request::OpenProject(path::absolute(&root).unwrap_or(root).into()),
        None => Request::Focus,
    }
}

/// This process's arguments, for restarting it.
pub fn relaunch_args() -> impl Iterator<Item = OsString> {
    env::args_os()
        .skip(1)
        .filter(|arg| arg != OsStr::new(RELAUNCHED))
        .chain([RELAUNCHED.into()])
}

/// What later launches asked for, until the app can act on it.
pub struct Requests {
    sender: UnboundedSender<Request>,
    receiver: UnboundedReceiver<Request>,
}

impl Requests {
    /// Start taking requests from later launches. If that fails, `claim` is given
    /// up: they could only wait for an answer and then refuse to start.
    pub fn listen(claim: &mut Option<Instance>) -> Self {
        let (sender, receiver) = mpsc::unbounded();
        if let Some(instance) = claim {
            let sender = sender.clone();
            let listening = instance.listen(move |request| sender.unbounded_send(request).is_ok());
            if let Err(err) = listening {
                log::warn!("can't take files from later launches: {err}");
                *claim = None;
            }
        }
        Self { sender, receiver }
    }

    /// Act on each request in turn, once `first_window` is up. Files go to `files`.
    pub fn serve(self, first_window: Task<()>, files: UnboundedSender<PathBuf>, cx: &mut App) {
        let Self {
            sender,
            mut receiver,
        } = self;
        // Turn launches away while quitting: they start a new copy after it.
        cx.on_app_quit(move |_| {
            sender.close_channel();
            async {}
        })
        .detach();
        cx.spawn(async move |cx| {
            first_window.await;
            while let Some(request) = receiver.next().await {
                cx.update(|cx| handle(request, &files, cx)).await;
            }
        })
        .detach();
    }
}

/// Do what another launch asked for.
fn handle(request: Request, files: &UnboundedSender<PathBuf>, cx: &mut App) -> Task<()> {
    match request {
        Request::Focus => {
            if let Some(window) = Workspaces::active_window(cx) {
                activate_window(window, cx);
            }
        }
        // Waited for, or a second request for it would not find its window.
        Request::OpenProject(root) => return show_project_window(root.into(), cx),
        // Opening one brings its window forward, and so does failing to.
        Request::OpenFiles(paths) => {
            for path in paths {
                let _ = files.unbounded_send(path.into());
            }
        }
    }
    Task::ready(())
}
