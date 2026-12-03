//! Sidebar connection rail and catalog browser.

use based_desktop::connection::ConnectionId;
use based_desktop::workspace::connection_tree::{CatalogSnapshot, ObjectKind};
use based_desktop::workspace::{TabSpec, Workspace};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext};

use based_desktop::connection::ConnectionOrigin;
use based_desktop::connection::{ConnectionConfig, ConnectionEntry, Environment};
use based_desktop::widgets::panel::tab_breadcrumb_for_connection;
use based_sqlite::config::SqliteConfig;

use crate::common::{
    connect_sqlite, connect_sqlite_tagged, open_workspace, seed_sqlite, settle, wait_until,
};

const SEED: &[&str] = &[
    "create table users (id integer primary key, name text)",
    "create table posts (id integer primary key, user_id integer)",
    "create view user_names as select name from users",
    "create trigger posts_ai after insert on posts begin select 1; end",
];

struct Tree {
    win: AnyWindowHandle,
    ws: Entity<Workspace>,
    conn: ConnectionId,
    _dir: tempfile::TempDir,
}

impl Tree {
    fn catalog(&self, cx: &mut TestAppContext) -> CatalogSnapshot {
        self.ws
            .read_with(cx, |ws, cx| ws.connection_tree().read(cx).catalog(cx))
    }

    fn names(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.catalog(cx)
            .objects
            .iter()
            .map(|o| o.display_name())
            .collect()
    }

    fn render(&self, cx: &mut TestAppContext) {
        cx.update_window(self.win, |_, window, cx| window.render_frame(cx))
            .unwrap();
        settle(cx);
    }

    fn click_object(&self, name: &str, cx: &mut TestAppContext) {
        let tree = self.ws.read_with(cx, |ws, _| ws.connection_tree().clone());
        cx.update_window(self.win, |_, window, cx| {
            assert!(
                tree.update(cx, |t, cx| t.click_object(name, window, cx)),
                "{name}"
            );
            window.render_frame(cx);
        })
        .unwrap();
        settle(cx);
    }

    fn tabs(&self, cx: &mut TestAppContext) -> Vec<TabSpec> {
        self.ws.read_with(cx, |ws, cx| {
            ws.tab_manager()
                .read(cx)
                .tabs
                .iter()
                .map(|t| t.spec.clone())
                .collect()
        })
    }
}

/// A connected SQLite database whose rail icon has been clicked.
fn opened(cx: &mut TestAppContext) -> Tree {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("demo.db");
    seed_sqlite(&db, SEED);
    let (win, ws) = open_workspace(cx);
    let conn = connect_sqlite(cx, &ws, "demo", &db);
    let tree = Tree {
        win,
        ws,
        conn,
        _dir: dir,
    };
    tree.render(cx);
    cx.update_window(win, |_, window, cx| window.click(("rail-conn", 0usize), cx))
        .unwrap();
    tree.render(cx);
    wait_until(cx, |cx| {
        tree.render(cx);
        !tree.catalog(cx).objects.is_empty()
    });
    tree
}

#[gpui_kit::test]
fn nothing_selected_without_connections(cx: &mut TestAppContext) {
    let (_win, ws) = open_workspace(cx);
    let snap = ws.read_with(cx, |ws, cx| ws.connection_tree().read(cx).catalog(cx));
    assert_eq!(snap.selected, None);
    assert!(snap.objects.is_empty());
}

#[gpui_kit::test]
fn clicking_a_connection_lists_its_objects(cx: &mut TestAppContext) {
    let tree = opened(cx);
    assert_eq!(tree.catalog(cx).selected, Some(tree.conn.clone()));
    let mut names = tree.names(cx);
    names.sort();
    assert_eq!(names, ["posts", "posts_ai", "user_names", "users"]);
    let kind = |n: &str, cx: &mut TestAppContext| {
        tree.catalog(cx)
            .objects
            .iter()
            .find(|o| o.name == n)
            .unwrap()
            .kind
    };
    assert_eq!(kind("users", cx), ObjectKind::Table);
    assert_eq!(kind("user_names", cx), ObjectKind::View);
    assert_eq!(kind("posts_ai", cx), ObjectKind::Trigger);
}

#[gpui_kit::test]
fn clicking_a_table_opens_its_data_viewer(cx: &mut TestAppContext) {
    let tree = opened(cx);
    tree.click_object("users", cx);
    assert!(tree.tabs(cx).contains(&TabSpec::DataViewer {
        conn_id: tree.conn.clone(),
        object: based_core::ObjectRef::bare("users"),
        filter: None,
    }));
}

#[gpui_kit::test]
fn clicking_a_trigger_opens_object_info(cx: &mut TestAppContext) {
    let tree = opened(cx);
    tree.click_object("posts_ai", cx);
    assert!(
        tree.tabs(cx)
            .iter()
            .any(|t| matches!(t, TabSpec::ObjectInfo { object, .. } if object.name == "posts_ai"))
    );
}

#[gpui_kit::test]
fn clicking_an_object_twice_keeps_one_tab(cx: &mut TestAppContext) {
    let tree = opened(cx);
    tree.click_object("users", cx);
    let n = tree.tabs(cx).len();
    tree.click_object("users", cx);
    assert_eq!(tree.tabs(cx).len(), n);
}

#[gpui_kit::test]
fn catalog_search_filters_and_clears(cx: &mut TestAppContext) {
    let tree = opened(cx);
    let tree_entity = tree.ws.read_with(cx, |ws, _| ws.connection_tree().clone());
    tree_entity.update(cx, |t, cx| t.search_catalog("post", cx));
    tree.render(cx);
    let mut names = tree.names(cx);
    names.sort();
    assert_eq!(names, ["posts", "posts_ai"]);
    tree_entity.update(cx, |t, cx| t.search_catalog("", cx));
    tree.render(cx);
    assert_eq!(tree.names(cx).len(), 4);
}

#[gpui_kit::test]
fn tab_footer_names_the_connection_and_marks_production(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("p.db");
    seed_sqlite(&db, SEED);
    let (_win, ws) = open_workspace(cx);
    let conn = connect_sqlite_tagged(cx, &ws, "shop", &db, vec!["production".into()]);
    let owner = ws.entity_id();
    let crumbs = cx.update(|cx| tab_breadcrumb_for_connection(&conn, owner, ["users"], cx));
    assert_eq!(
        crumbs.segments,
        ["shop", "users"],
        "SQLite has no database segment"
    );
    assert_eq!(crumbs.environment, Some(Environment::Production));
}

#[gpui_kit::test]
fn structure_tab_shows_references_both_ways(cx: &mut TestAppContext) {
    use crate::common::strip::{open_tab, specs};
    use based_desktop::workspace::panels::table_inspector::TableInspectorPanel;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("s.db");
    seed_sqlite(
        &db,
        &[
            "create table customers (id integer primary key, email text unique)",
            "create table orders (id integer primary key, customer_id integer references customers, total numeric not null default 0)",
            "create table items (order_id integer references orders (id), sku text)",
        ],
    );
    let (win, ws) = open_workspace(cx);
    let conn = connect_sqlite(cx, &ws, "shop", &db);
    open_tab(
        win,
        &ws,
        TabSpec::Inspector {
            conn_id: conn.clone(),
            object: based_core::ObjectRef::bare("orders"),
        },
        cx,
    );
    let panel = ws.read_with(cx, |ws, cx| {
        ws.tab_manager()
            .read(cx)
            .tabs
            .iter()
            .find_map(|t| t.downcast::<TableInspectorPanel>())
            .expect("structure tab")
    });
    wait_until(cx, |cx| panel.read_with(cx, |p, _| p.structure().is_some()));
    let (fk, referenced_by) = panel.read_with(cx, |p, _| {
        let spec = p.structure().unwrap();
        let fk = spec.columns[1]
            .references
            .clone()
            .expect("customer_id references customers");
        (fk, spec.referenced_by.clone())
    });
    assert_eq!(
        (fk.table.name.as_str(), fk.column.as_str()),
        ("customers", "id")
    );
    assert_eq!(referenced_by.len(), 1);
    assert_eq!(referenced_by[0].from_table.name, "items");

    cx.update_window(win, |_, window, cx| {
        window.render_frame(cx);
        window.click("structure-open-data", cx);
    })
    .unwrap();
    wait_until(cx, |cx| {
        cx.update_window(win, |_, window, _| window.refresh()).ok();
        specs(&ws, cx)
            .iter()
            .any(|s| matches!(s, TabSpec::DataViewer { object, .. } if object.name == "orders"))
    });
}

#[gpui_kit::test]
fn selection_follows_its_connection_when_a_project_connection_sorts_ahead(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.db"), dir.path().join("b.db"));
    seed_sqlite(&a, SEED);
    seed_sqlite(&b, SEED);
    let (_win, ws) = open_workspace(cx);
    connect_sqlite(cx, &ws, "user:a", &a);
    let second = connect_sqlite(cx, &ws, "user:b", &b);
    let tree = ws.read_with(cx, |ws, _| ws.connection_tree().clone());
    tree.update(cx, |t, cx| t.focus_connection_by_id(&second, cx));
    assert_eq!(
        tree.read_with(cx, |t, cx| t.catalog(cx)).selected,
        Some(second.clone())
    );

    // A project reload adds a connection; project connections sort ahead of personal ones,
    // so every personal connection moves down one place.
    let registry = ws.read_with(cx, |ws, _| ws.registry().clone());
    registry.update(cx, |reg, cx| {
        let config = ConnectionConfig::SQLite(SqliteConfig {
            path: dir.path().join("p.db"),
            read_only: false,
            pragma: None,
        });
        let entry = ConnectionEntry::new(ConnectionId::parse("p"), "p".into(), config, vec![]);
        reg.sync_origin_entries(ConnectionOrigin::Project, vec![entry], cx);
    });
    settle(cx);

    let first_id = registry.read_with(cx, |reg, cx| reg.connections()[0].read(cx).id.clone());
    assert_eq!(
        first_id,
        ConnectionId::parse("p"),
        "the project connection sorted first"
    );
    assert_eq!(
        tree.read_with(cx, |t, cx| t.catalog(cx)).selected,
        Some(second),
        "still the connection the user picked"
    );
    assert_eq!(
        tree.read_with(cx, |t, cx| t
            .selected_connection_entry(cx)
            .map(|e| e.read(cx).id.clone())),
        Some(ConnectionId::parse("user:b"))
    );
}
