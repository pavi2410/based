//! Opening SQLite files from outside the app: `based file.db`, a double-click in
//! the file manager, or a drop on a window.
//!
//! Linux and Windows pass the file as an argument; macOS sends a `file://` URL,
//! possibly before the first window exists. Both go through one queue, drained in
//! order once that window is up, so opening the same file twice finds the first.
//! Files that arrive together share one error dialog.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use based_sqlite::{SqlitePathContext, check_database_file, resolve_sqlite_path};
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::{App, AsyncApp, Context, Entity, Task, Window, WindowId};
use tokio::task::spawn_blocking;
use url::Url;

use super::launch::activate_window;
use crate::connection::{
    ConnectionConfig, ConnectionDraft, ConnectionId, ConnectionState, OpenedConnection,
    open_connection,
};
use crate::db;
use crate::sqlite::SqliteConfig;
use crate::workspace::wizard_logic::save_label_from_config;
use crate::workspace::{Workspace, Workspaces, notify};

/// How many queued files are opened as one batch. Its buffer is allocated up front.
const MAX_BATCH: usize = 256;

/// How many files the error dialog names.
const MAX_ERRORS: usize = 5;

/// The files named on the command line, as absolute paths. Flags are skipped.
pub fn paths_from_args() -> Vec<PathBuf> {
    let base = launch_dir();
    env::args_os()
        .skip(1)
        .filter_map(|arg| path_from_arg(&arg, &base))
        .collect()
}

/// The folder relative arguments are relative to. An AppImage changes folder
/// before it starts the app and leaves the original one in `OWD`.
fn launch_dir() -> PathBuf {
    env::var_os("APPDIR")
        .and_then(|_| env::var_os("OWD"))
        .map(PathBuf::from)
        .or_else(|| env::current_dir().ok())
        .unwrap_or_default()
}

fn path_from_arg(arg: &OsStr, base: &Path) -> Option<PathBuf> {
    if let Some(url) = arg.to_str().filter(|arg| arg.starts_with("file://")) {
        return path_from_url(url);
    }
    let bytes = arg.as_encoded_bytes();
    (!bytes.is_empty() && !bytes.starts_with(b"-")).then(|| base.join(arg))
}

/// The file a `file://` URL names; `None` for any other URL.
pub fn path_from_url(url: &str) -> Option<PathBuf> {
    Url::parse(url)
        .ok()
        .filter(|url| url.scheme() == "file")?
        .to_file_path()
        .ok()
}

/// Open the files `queue` delivers, one at a time, once `first_window` is up.
pub fn open_queued(first_window: Task<()>, queue: UnboundedReceiver<PathBuf>, cx: &mut App) {
    cx.spawn(async move |cx| {
        first_window.await;
        let mut batches = queue.ready_chunks(MAX_BATCH);
        while let Some(paths) = batches.next().await {
            cx.update(|cx| open_files(paths, cx)).await;
        }
    })
    .detach();
}

/// Connect to each SQLite database in the active window, or switch to the window
/// that already has it open. One dialog reports all that failed.
pub fn open_files(paths: Vec<PathBuf>, cx: &mut App) -> Task<()> {
    open_all(None, paths, cx)
}

/// [`open_files`], but in `window`: one dropped on need not be the active one.
pub fn open_files_in(window: WindowId, paths: Vec<PathBuf>, cx: &mut App) -> Task<()> {
    open_all(Some(window), paths, cx)
}

fn open_all(target: Option<WindowId>, paths: Vec<PathBuf>, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        let mut errors = Vec::new();
        for path in paths {
            if let Err(err) = connect_file(target, path, cx).await {
                log::warn!("open file failed: {err:#}");
                errors.push(format!("{err:#}"));
            }
        }
        if !errors.is_empty() {
            cx.update(|cx| show_errors(target, &errors, cx));
        }
    })
}

/// The workspace in `target`, else the active one.
fn workspace(target: Option<WindowId>, cx: &App) -> Option<Entity<Workspace>> {
    target
        .and_then(|window| Workspaces::for_window_id(window, cx))
        .or_else(|| Workspaces::active(cx))
}

fn show_errors(target: Option<WindowId>, errors: &[String], cx: &mut App) {
    let Some(ws) = workspace(target, cx) else {
        return;
    };
    let (title, detail) = error_text(errors);
    let window = ws.read(cx).window_id();
    activate_window(window, cx);
    in_window(&ws, cx, |_, window, cx| {
        notify::alert_error(title, detail, window, cx);
    });
}

/// The dialog's title and text. A long list is cut short to keep it on screen.
fn error_text(errors: &[String]) -> (String, String) {
    let title = match errors.len() {
        1 => "Couldn't open file".to_string(),
        n => format!("Couldn't open {n} files"),
    };
    let mut lines = errors[..errors.len().min(MAX_ERRORS)].to_vec();
    if errors.len() > MAX_ERRORS {
        lines.push(format!("And {} more.", errors.len() - MAX_ERRORS));
    }
    (title, lines.join("\n"))
}

async fn connect_file(
    target: Option<WindowId>,
    path: PathBuf,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let checked = path.clone();
    let canonical = db::run(cx, async move {
        Ok(spawn_blocking(move || check_database_file(&checked)).await??)
    })
    .await?;
    if cx.update(|cx| show_if_open(&canonical, cx)) {
        return Ok(());
    }

    let config = ConnectionConfig::SQLite(SqliteConfig {
        path,
        read_only: false,
        // Leave the file's own journal mode alone.
        pragma: None,
    });
    let opened = cx
        .update(|cx| open_connection(config.clone(), cx))
        .await
        .map_err(|err| anyhow::anyhow!(err.display_message()))?;
    cx.update(|cx| attach(target, &canonical, config, opened, cx))
}

fn attach(
    target: Option<WindowId>,
    canonical: &Path,
    config: ConnectionConfig,
    opened: OpenedConnection,
    cx: &mut App,
) -> anyhow::Result<()> {
    let Some(ws) = workspace(target, cx) else {
        if let OpenedConnection::Sqlite(conn) = opened {
            db::close_sqlite_pool(conn.pool);
        }
        anyhow::bail!("No window is open.");
    };
    // Named after the file, so its tabs come back the next time it is opened.
    let id = ConnectionId::unsaved(&canonical.to_string_lossy());
    let draft = ConnectionDraft {
        label: save_label_from_config("", &config),
        config,
        tags: vec![],
    };
    ws.update(cx, |ws, cx| {
        ws.attach_wizard_session(draft, opened, id.clone(), false, cx);
    });
    show_catalog(&ws, &id, cx);
    let window = ws.read(cx).window_id();
    activate_window(window, cx);
    Ok(())
}

/// Bring up the live connection to `canonical`, if any window has one.
fn show_if_open(canonical: &Path, cx: &mut App) -> bool {
    let Some((window, id)) = find_open(canonical, cx) else {
        return false;
    };
    let Some(ws) = Workspaces::for_window_id(window, cx) else {
        return false;
    };
    let focused = in_window(&ws, cx, |ws, window, cx| {
        ws.focus_connection_tab(&id, window, cx)
    });
    if focused == Some(true) {
        let tree = ws.read(cx).connection_tree().clone();
        tree.update(cx, |tree, cx| {
            tree.select_connection(&id, cx);
            tree.set_connection_expanded(&id, true, cx);
        });
    } else {
        show_catalog(&ws, &id, cx);
    }
    activate_window(window, cx);
    true
}

fn find_open(canonical: &Path, cx: &App) -> Option<(WindowId, ConnectionId)> {
    Workspaces::all(cx).into_iter().find_map(|ws| {
        let ws = ws.read(cx);
        let paths = SqlitePathContext {
            project_dir: ws.project_dir(cx),
        };
        ws.registry()
            .read(cx)
            .connections()
            .iter()
            .map(|entry| entry.read(cx))
            .find(|entry| match (&entry.config, &entry.state) {
                (ConnectionConfig::SQLite(config), ConnectionState::Connected(_)) => {
                    fs::canonicalize(resolve_sqlite_path(&config.path, &paths))
                        .is_ok_and(|open| open == canonical)
                }
                _ => false,
            })
            .map(|entry| (ws.window_id(), entry.id.clone()))
    })
}

fn show_catalog(ws: &Entity<Workspace>, id: &ConnectionId, cx: &mut App) {
    let tree = ws.read(cx).connection_tree().clone();
    tree.update(cx, |tree, cx| tree.show_connected(id, cx));
    // Now, not on the next render: the next file in the queue looks for this tab.
    in_window(ws, cx, Workspace::apply_requests);
}

/// Update `ws` along with the window it fills; `None` if that window is gone.
fn in_window<R>(
    ws: &Entity<Workspace>,
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> Option<R> {
    let id = ws.read(cx).window_id();
    let handle = cx.windows().into_iter().find(|w| w.window_id() == id)?;
    handle
        .update(cx, |_, window, cx| {
            ws.update(cx, |ws, cx| f(ws, window, cx))
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(arg: &str) -> Option<PathBuf> {
        path_from_arg(OsStr::new(arg), Path::new("/work"))
    }

    #[test]
    fn a_long_error_list_is_cut_short() {
        let errors: Vec<_> = (1..=7).map(|n| format!("{n} does not exist.")).collect();
        let (title, detail) = error_text(&errors);
        assert_eq!(title, "Couldn't open 7 files");
        assert_eq!(detail.lines().count(), MAX_ERRORS + 1);
        assert!(detail.ends_with("5 does not exist.\nAnd 2 more."));
    }

    #[test]
    #[cfg(unix)]
    fn arguments_become_absolute_paths() {
        assert_eq!(arg("a.db"), Some("/work/a.db".into()));
        assert_eq!(arg("/data/a.db"), Some("/data/a.db".into()));
        assert_eq!(arg("./-a.db"), Some("/work/./-a.db".into()));
        assert_eq!(
            arg("file:///data/my%20%D0%B1%D0%B0%D0%B7%D0%B0.db"),
            Some("/data/my база.db".into())
        );
    }

    #[test]
    fn flags_and_blanks_are_not_files() {
        assert_eq!(arg("--version"), None);
        assert_eq!(arg("-psn_0_1"), None);
        assert_eq!(arg(""), None);
    }

    #[test]
    fn only_file_urls_name_files() {
        assert_eq!(path_from_url("https://example.com/a.db"), None);
        assert_eq!(path_from_url("a.db"), None);
    }
}
