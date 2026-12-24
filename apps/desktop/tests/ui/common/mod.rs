//! Shared fixtures: isolated process env, app globals, and a Workspace window.
#![allow(dead_code)]

pub mod strip;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use std::{fs, thread};

use based_desktop::app::paths::AppPaths;
use based_desktop::connection::{ConnectionConfig, ConnectionDraft, ConnectionId, open_connection};
use based_desktop::db::Tokio;
use based_desktop::workspace::boot::WorkspaceEnv;
use based_desktop::workspace::connection_tree::ObjectKind;
use based_desktop::workspace::tabs::{SessionScope, SessionSnapshot};
use based_desktop::workspace::{TabSpec, Workspace};
use based_desktop::{init_globals, storage};
use based_sqlite::config::SqliteConfig;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Focusable, Point, TestAppContext,
    WindowBounds, WindowHandle, WindowOptions, base::Root, px, size,
};
use tokio::runtime::Builder;

/// Per-process scratch dir for fixtures that need no cleanup (metadata DBs, empty trees).
fn sandbox() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().expect("tempdir").keep();
        fs::create_dir_all(dir.join("personal")).expect("personal dir");
        dir
    })
}

/// `key` behind the platform's primary modifier, matching the app's bindings:
/// ⌘ on macOS, Ctrl elsewhere.
pub fn primary(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

/// Initialise app globals over `personal_root` with isolated prefs and metadata store.
pub fn init_app(cx: &mut TestAppContext, personal_root: &Path) {
    let dir = sandbox().clone();
    let unique = uuid::Uuid::new_v4();
    // Tokio workers (metadata store, session save) wake GPUI tasks from other threads.
    cx.executor().allow_parking();
    cx.update(|cx: &mut App| {
        cx.set_global(AppPaths {
            personal_root: personal_root.to_path_buf(),
            prefs_path: dir.join(format!("prefs-{unique}.toml")),
        });
        init_globals(cx);
        storage::init_at(cx, &dir.join(format!("meta-{unique}.db"))).expect("metadata store");
    });
}

/// Workspace with no project and an empty personal tree.
pub fn open_workspace(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Workspace>) {
    open_with(cx, no_project_env())
}

/// Workspace over the project at `project_dir` (a folder containing `.based/`).
pub fn open_project(
    cx: &mut TestAppContext,
    project_dir: &Path,
) -> (AnyWindowHandle, Entity<Workspace>) {
    open_with(
        cx,
        WorkspaceEnv {
            project_dir: Some(project_dir.to_path_buf()),
            ..no_project_env()
        },
    )
}

pub fn no_project_env() -> WorkspaceEnv {
    WorkspaceEnv {
        project_dir: None,
        personal_root: sandbox().join("personal"),
    }
}

/// Initialise the app, then open a workspace window.
pub fn open_with(
    cx: &mut TestAppContext,
    workspace_env: WorkspaceEnv,
) -> (AnyWindowHandle, Entity<Workspace>) {
    init_app(cx, &workspace_env.personal_root);
    open_window(cx, workspace_env)
}

/// Open another production [`Workspace`] window (1200×800) in an already initialised app.
///
/// Sharing the app means sharing its metadata store: a second window is a relaunch
/// as far as session restore is concerned.
pub fn open_window(
    cx: &mut TestAppContext,
    workspace_env: WorkspaceEnv,
) -> (AnyWindowHandle, Entity<Workspace>) {
    let opening = cx.update(|cx| {
        let bounds = Bounds {
            origin: Point::default(),
            size: size(px(1200.), px(800.)),
        };
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| Workspace::with_env(workspace_env, window, cx)),
        )
    });
    let (win, ws) = cx
        .foreground_executor()
        .block_test(opening)
        .expect("open workspace window");
    let _: WindowHandle<Root> = win.downcast().expect("Root");
    // Key bindings route through the focused element.
    cx.update_window(win, |_, window, cx| {
        ws.read(cx).focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle(cx);
    (win, ws)
}

/// Drain deferred effects (dock layout sync, session save) so reads see settled state.
pub fn settle(cx: &mut TestAppContext) {
    cx.run_until_parked();
}

/// Create a SQLite file at `path` and run `statements` against it.
pub fn seed_sqlite(path: &Path, statements: &[&str]) {
    use sqlx::{AssertSqlSafe, Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let rt = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("seed runtime");
    rt.block_on(async {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let mut conn = SqliteConnection::connect_with(&opts)
            .await
            .expect("seed db");
        for sql in statements {
            sqlx::query(AssertSqlSafe(*sql))
                .execute(&mut conn)
                .await
                .expect("seed sql");
        }
    });
}

/// Open the SQLite file at `path` and attach it to the workspace as a live connection.
pub fn connect_sqlite(
    cx: &mut TestAppContext,
    ws: &Entity<Workspace>,
    id: &str,
    path: &Path,
) -> ConnectionId {
    connect_sqlite_tagged(cx, ws, id, path, vec![])
}

/// [`connect_sqlite`] with connection tags (e.g. `"production"`).
pub fn connect_sqlite_tagged(
    cx: &mut TestAppContext,
    ws: &Entity<Workspace>,
    id: &str,
    path: &Path,
    tags: Vec<String>,
) -> ConnectionId {
    attach_sqlite(cx, ws, id, path, tags, false)
}

/// [`connect_sqlite`] the way the connection form does it: the catalog opens and
/// the workspace gets the connection's first tab.
pub fn connect_sqlite_and_open(
    cx: &mut TestAppContext,
    ws: &Entity<Workspace>,
    id: &str,
    path: &Path,
) -> ConnectionId {
    attach_sqlite(cx, ws, id, path, vec![], true)
}

fn attach_sqlite(
    cx: &mut TestAppContext,
    ws: &Entity<Workspace>,
    id: &str,
    path: &Path,
    tags: Vec<String>,
    open_catalog: bool,
) -> ConnectionId {
    let config = ConnectionConfig::SQLite(SqliteConfig {
        path: path.to_path_buf(),
        read_only: false,
        pragma: None,
    });
    let task = cx.update(|cx| open_connection(config.clone(), cx));
    let opened = cx
        .foreground_executor()
        .block_test(task)
        .expect("open sqlite");
    let conn_id = ConnectionId::parse(id);
    let session = conn_id.clone();
    ws.update(cx, |ws, cx| {
        ws.attach_wizard_session(
            ConnectionDraft {
                label: id.to_string(),
                config,
                tags,
            },
            opened,
            session,
            open_catalog,
            cx,
        )
    });
    settle(cx);
    conn_id
}

/// Poll until `done` holds: Tokio work finishes off the test scheduler's thread.
pub fn wait_until(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    for _ in 0..300 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("condition not reached in time");
}

/// The no-project session as currently stored (what the next launch would restore).
pub fn saved_session(cx: &mut TestAppContext) -> SessionSnapshot {
    saved_session_in(cx, &SessionScope::for_project(None))
}

/// The session stored for `scope`.
pub fn saved_session_in(cx: &mut TestAppContext, scope: &SessionScope) -> SessionSnapshot {
    cx.update(|cx| {
        let store = storage::store(cx);
        Tokio::handle(cx).block_on(SessionSnapshot::load(&store, scope))
    })
}

/// The specs of the stored session's tabs, in order.
pub fn saved_specs(cx: &mut TestAppContext) -> Vec<TabSpec> {
    saved_session(cx).tabs.into_iter().map(|t| t.spec).collect()
}

/// Store `snapshot` as if a previous run with no project had saved it.
pub fn store_session(cx: &mut TestAppContext, snapshot: &SessionSnapshot) {
    store_session_in(cx, &SessionScope::for_project(None), snapshot);
}

/// Store `snapshot` for `scope` as if a previous run had saved it.
pub fn store_session_in(cx: &mut TestAppContext, scope: &SessionScope, snapshot: &SessionSnapshot) {
    cx.update(|cx| {
        let store = storage::store(cx);
        Tokio::handle(cx)
            .block_on(snapshot.save(&store, scope))
            .expect("save session");
    });
}

/// An object-info tab spec on a placeholder connection (needs no live connection).
pub fn info(name: &str) -> TabSpec {
    TabSpec::ObjectInfo {
        conn_id: ConnectionId::parse("t"),
        object: based_core::ObjectRef::bare(name),
        kind: ObjectKind::Trigger,
    }
}
