//! Data viewer: paging, filtering and refresh against a real SQLite table.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use based_desktop::app::prefs;
use based_desktop::connection::ConnectionId;
use based_desktop::widgets::virtual_table::sort_column;
use based_desktop::workspace::panels::data_view::PageSnapshot;
use based_desktop::workspace::panels::data_viewer::DataViewerPanel;
use based_desktop::workspace::tabs::DrillFilter;
use based_desktop::workspace::{TabSpec, Workspace};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, Modifiers, TestAppContext};

use crate::common::strip::open_tab as open_spec;
use crate::common::{connect_sqlite, open_workspace, seed_sqlite, settle, wait_until};

const SEED: &[&str] = &[
    "create table items (id integer primary key, grp text, label text)",
    "with recursive n(i) as (select 1 union all select i + 1 from n where i < 120)
     insert into items select i, case when i % 2 = 0 then 'even' else 'odd' end, 'item' || i from n",
];

struct Viewer {
    win: AnyWindowHandle,
    panel: Entity<DataViewerPanel>,
    db: PathBuf,
    _dir: tempfile::TempDir,
}

impl Viewer {
    fn snap(&self, cx: &mut TestAppContext) -> PageSnapshot {
        self.panel.read_with(cx, |p, cx| p.page_snapshot(cx))
    }

    /// Wait until a load finished and rows (or an empty total) are in.
    fn loaded(&self, cx: &mut TestAppContext) -> PageSnapshot {
        wait_until(cx, |cx| {
            let s = self.snap(cx);
            !s.loading && !s.columns.is_empty()
        });
        self.snap(cx)
    }

    fn click(&self, id: &'static str, cx: &mut TestAppContext) {
        cx.update_window(self.win, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        settle(cx);
    }
}

fn open_viewer(cx: &mut TestAppContext, filter: Option<DrillFilter>) -> Viewer {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("demo.db");
    seed_sqlite(&db, SEED);
    let (win, ws) = open_workspace(cx);
    cx.update(|cx| prefs::set_page_size(50, cx));
    let conn = connect_sqlite(cx, &ws, "demo", &db);
    open_tab(cx, win, &ws, conn, filter);
    let panel = ws.read_with(cx, |ws, cx| {
        ws.tab_manager()
            .read(cx)
            .tabs
            .iter()
            .find_map(|t| t.downcast::<DataViewerPanel>())
            .expect("data viewer tab")
    });
    Viewer {
        win,
        panel,
        db,
        _dir: dir,
    }
}

fn open_tab(
    cx: &mut TestAppContext,
    win: AnyWindowHandle,
    ws: &Entity<Workspace>,
    conn_id: ConnectionId,
    filter: Option<DrillFilter>,
) {
    let spec = TabSpec::DataViewer {
        conn_id,
        object: based_core::ObjectRef::bare("items"),
        filter,
    };
    open_spec(win, ws, spec, cx);
}

#[gpui_kit::test]
fn first_page_loads(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    let s = v.loaded(cx);
    assert_eq!(s.columns, ["id", "grp", "label"]);
    assert_eq!((s.total, s.offset, s.rows.len()), (120, 0, 50));
    assert_eq!(s.rows[0], ["1", "odd", "item1"]);
}

#[gpui_kit::test]
fn sorting_orders_the_whole_table_not_the_page(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    v.loaded(cx);
    let panel = v.panel.clone();
    cx.update_window(v.win, |_, window, cx| {
        let table = panel.read(cx).table_state();
        table.update(cx, |t, cx| sort_column(t, 0, false, window, cx));
    })
    .unwrap();
    wait_until(cx, |cx| {
        let s = v.snap(cx);
        !s.loading && s.rows.first().is_some_and(|r| r[0] == "120")
    });
    let s = v.snap(cx);
    assert_eq!(
        s.rows[0][0], "120",
        "descending starts at the table's last id"
    );
    assert_eq!(s.rows[49][0], "71");

    v.panel.update(cx, |p, cx| p.show_page(2, cx));
    wait_until(cx, |cx| v.snap(cx).offset == 50 && !v.snap(cx).loading);
    assert_eq!(
        v.snap(cx).rows[0][0],
        "70",
        "the next page continues the order"
    );
}

/// Click the sort arrow of column `col`, holding Shift to add it to the sort.
fn click_sort(v: &Viewer, col: usize, shift: bool, cx: &mut TestAppContext) {
    let modifiers = Modifiers {
        shift,
        ..Default::default()
    };
    cx.update_window(v.win, |_, window, cx| {
        window.render_frame(cx);
        window.click_with_modifiers(("icon-sort", col), modifiers, cx);
    })
    .unwrap();
    settle(cx);
}

#[gpui_kit::test]
fn shift_click_adds_a_second_sort_column(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    v.loaded(cx);
    let first = |v: &Viewer, id: &str, cx: &mut TestAppContext| {
        wait_until(cx, |cx| {
            let s = v.snap(cx);
            !s.loading && s.rows.first().is_some_and(|r| r[0] == id)
        });
    };
    click_sort(&v, 1, false, cx);
    first(&v, "1", cx);
    assert_eq!(
        v.snap(cx).rows[0][1],
        "odd",
        "grp descending, id breaks ties"
    );
    click_sort(&v, 0, true, cx);
    first(&v, "119", cx);
    assert_eq!(v.snap(cx).rows[0][1], "odd", "grp still sorts first");

    v.panel
        .update(cx, |p, cx| p.toggle_column_by_key("grp", cx));
    first(&v, "120", cx);
    click_sort(&v, 0, false, cx);
    first(&v, "1", cx);
}

#[gpui_kit::test]
fn paging_moves_the_window(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    v.loaded(cx);
    v.panel.update(cx, |p, cx| p.show_page(3, cx));
    wait_until(cx, |cx| v.snap(cx).offset == 100 && !v.snap(cx).loading);
    let s = v.snap(cx);
    assert_eq!(s.rows.len(), 20, "last page is partial");
    assert_eq!(s.rows[0][0], "101");
}

#[gpui_kit::test]
fn page_size_pref_applies_to_new_viewers(cx: &mut TestAppContext) {
    let (win, ws) = open_workspace(cx);
    cx.update(|cx| prefs::set_page_size(100, cx));
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("demo.db");
    seed_sqlite(&db, SEED);
    let conn = connect_sqlite(cx, &ws, "demo", &db);
    open_tab(cx, win, &ws, conn, None);
    let panel = ws.read_with(cx, |ws, cx| {
        ws.tab_manager()
            .read(cx)
            .tabs
            .iter()
            .find_map(|t| t.downcast::<DataViewerPanel>())
            .unwrap()
    });
    wait_until(cx, |cx| {
        panel.read_with(cx, |p, cx| p.page_snapshot(cx).rows.len() == 100)
    });
}

#[gpui_kit::test]
fn opens_with_a_drill_filter(cx: &mut TestAppContext) {
    let v = open_viewer(
        cx,
        Some(DrillFilter {
            column: "grp".into(),
            value: "even".into(),
        }),
    );
    wait_until(cx, |cx| v.snap(cx).total == 60);
    let s = v.snap(cx);
    assert!(s.rows.iter().all(|r| r[1] == "even"), "{:?}", s.rows);
}

#[gpui_kit::test]
fn clear_filter_restores_all_rows(cx: &mut TestAppContext) {
    let v = open_viewer(
        cx,
        Some(DrillFilter {
            column: "grp".into(),
            value: "even".into(),
        }),
    );
    wait_until(cx, |cx| v.snap(cx).total == 60);
    v.click("filter-island-x-0", cx);
    wait_until(cx, |cx| v.snap(cx).total == 120);
}

#[gpui_kit::test]
fn refresh_picks_up_new_rows(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    v.loaded(cx);
    seed_sqlite(&v.db, &["insert into items values (121, 'odd', 'item121')"]);
    v.click("sqlite-dv-refresh", cx);
    wait_until(cx, |cx| v.snap(cx).total == 121);
}

#[gpui_kit::test]
fn hiding_a_column_drops_it_and_showing_restores_it(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    let before = v.loaded(cx);
    assert!(before.columns.contains(&"grp".to_string()));
    v.panel
        .update(cx, |p, cx| p.toggle_column_by_key("grp", cx));
    let hidden = v.snap(cx);
    assert!(!hidden.columns.contains(&"grp".to_string()));
    assert_eq!(hidden.rows[0].len(), before.columns.len() - 1);
    v.panel
        .update(cx, |p, cx| p.toggle_column_by_key("grp", cx));
    assert_eq!(v.snap(cx).columns, before.columns);
}

/// Ids (first column) of the rows a menu opened on `row_ix` would copy.
fn copied_ids(v: &Viewer, row_ix: usize, cx: &mut TestAppContext) -> Vec<String> {
    v.panel.read_with(cx, |p, cx| {
        let table = p.table_state();
        let rows = table.read(cx).delegate().rows_to_copy(row_ix);
        rows.iter().map(|r| r[0].display.to_string()).collect()
    })
}

#[gpui_kit::test]
fn copying_takes_every_selected_row_or_the_clicked_one(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    v.loaded(cx);
    let table = v.panel.read_with(cx, |p, _| p.table_state());
    table.update(cx, |t, cx| t.set_selected_rows([4, 1, 2], cx));
    settle(cx);
    assert_eq!(copied_ids(&v, 2, cx), ["2", "3", "5"]);
    assert_eq!(copied_ids(&v, 7, cx), ["8"], "outside the selection");
}

#[gpui_kit::test]
fn a_new_page_drops_the_row_selection(cx: &mut TestAppContext) {
    let v = open_viewer(cx, None);
    v.loaded(cx);
    let table = v.panel.read_with(cx, |p, _| p.table_state());
    table.update(cx, |t, cx| t.set_selected_rows([0, 1], cx));
    settle(cx);
    v.panel.update(cx, |p, cx| p.show_page(2, cx));
    wait_until(cx, |cx| v.snap(cx).offset == 50 && !v.snap(cx).loading);
    settle(cx);
    assert_eq!(table.read_with(cx, |t, cx| t.selected_row_count(cx)), 0);
    assert_eq!(copied_ids(&v, 0, cx), ["51"]);
}

/// A source whose pages answer only when the test releases them, so the order replies
/// arrive in is the test's choice, not the scheduler's.
mod gated {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use based_core::{ColumnCatalog, PageSort};
    use based_desktop::widgets::filter_bar::FilterSet;
    use based_desktop::widgets::virtual_table::{Cell, data_column};
    use based_desktop::workspace::panels::data_viewer::{DataSource, Fut, PageData};
    use futures::channel::oneshot;

    #[derive(Default)]
    pub struct GatedSource {
        gates: Mutex<HashMap<u64, oneshot::Receiver<()>>>,
        requested: AtomicUsize,
        settled: Arc<AtomicUsize>,
    }

    /// Counts a page request as settled when its future goes away: answered or cancelled.
    struct Settled(Arc<AtomicUsize>);

    impl Drop for Settled {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl GatedSource {
        /// Hold the page at `offset` until the returned sender fires.
        pub fn gate(&self, offset: u64) -> oneshot::Sender<()> {
            let (tx, rx) = oneshot::channel();
            self.gates.lock().unwrap().insert(offset, rx);
            tx
        }

        /// Every page request made so far has finished or been cancelled. (A load cancelled
        /// before it reached `page()` never makes a request at all.)
        pub fn all_settled(&self) -> bool {
            self.settled.load(Ordering::SeqCst) == self.requested.load(Ordering::SeqCst)
        }
    }

    impl DataSource for GatedSource {
        fn panel_name(&self) -> &'static str {
            "GatedDataViewer"
        }
        fn id(&self) -> &'static str {
            "gated-dv"
        }
        fn path(&self) -> Vec<String> {
            vec!["gated".into()]
        }
        fn catalog(&self) -> Fut<ColumnCatalog> {
            Box::pin(async { Ok(ColumnCatalog::default()) })
        }
        fn page(
            &self,
            _filter: Option<FilterSet>,
            _sort: Vec<PageSort>,
            offset: u64,
            _limit: u64,
            _catalog: ColumnCatalog,
        ) -> Fut<PageData> {
            self.requested.fetch_add(1, Ordering::SeqCst);
            let gate = self.gates.lock().unwrap().remove(&offset);
            let settled = Settled(self.settled.clone());
            Box::pin(async move {
                let _settled = settled;
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                Ok(PageData {
                    total: 150,
                    columns: vec![data_column("v", "v")],
                    rows: vec![vec![Cell::text(format!("page at {offset}"))]],
                })
            })
        }
    }
}

#[gpui_kit::test]
fn a_slower_older_page_never_replaces_the_newer_one(cx: &mut TestAppContext) {
    let (win, _ws) = open_workspace(cx);
    cx.update(|cx| prefs::set_page_size(50, cx));
    let source = Arc::new(gated::GatedSource::default());
    let first = source.gate(0);
    let page_two = source.gate(50);
    let page_three = source.gate(100);

    let panel = cx
        .update_window(win, |_, window, cx| {
            let source = source.clone();
            cx.new(|cx| {
                DataViewerPanel::new(source, ConnectionId::parse("gated"), None, window, cx)
            })
        })
        .unwrap();
    let rows = |cx: &mut TestAppContext| panel.read_with(cx, |p, cx| p.page_snapshot(cx));
    first.send(()).unwrap();
    wait_until(cx, |cx| !rows(cx).loading);

    panel.update(cx, |p, cx| p.show_page(2, cx));
    panel.update(cx, |p, cx| p.show_page(3, cx));
    assert!(rows(cx).loading);

    // The newer page answers first, then the older one straggles in.
    page_three.send(()).unwrap();
    wait_until(cx, |cx| !rows(cx).loading);
    let _ = page_two.send(());
    wait_until(cx, |_| source.all_settled());
    // Give a stale reply every chance to reach the panel before checking it didn't.
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }

    let snap = rows(cx);
    assert_eq!(snap.rows, [["page at 100"]], "{snap:?}");
    assert_eq!(snap.offset, 100);
    assert!(!snap.loading);
}
