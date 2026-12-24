// VirtualTable: a DataTable<RowDelegate> for displaying typed cell rows.
// The DataTable widget in gpui-kit already virtualizes rows internally,
// so this is a thin wrapper / type alias for the RowDelegate-based table.

use std::collections::HashSet;
use std::mem;
use std::rc::Rc;

use based_core::{PageSort, Value};
use gpui_kit::component::{
    SelectionKey, StyleSized,
    menu::{ContextMenuExt, PopupMenu},
    table::{Column, ColumnSort, TableDelegate, TableState},
};
use gpui_kit::{prelude::*, *};

use crate::app::prefs;
use crate::widgets::cell_render::{grid_cell_kind, render_grid_cell};
use crate::widgets::column_header::{ColumnMeta, render_column_header, reorder_column_meta};
use crate::widgets::same_value::{self, SameValueMatch};

pub use crate::widgets::column_header::{align_meta_to_columns, meta_from_query_type};

/// One grid cell: the typed value and its display text, formatted once at load
/// so rendering a frame doesn't re-format every visible cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub value: Value,
    pub display: SharedString,
}

impl Cell {
    pub fn new(value: Value) -> Self {
        let display = value.display().into();
        Self { value, display }
    }

    /// A plain text cell (metadata grids, labels).
    pub fn text(s: impl Into<SharedString>) -> Self {
        let display: SharedString = s.into();
        Self {
            value: Value::text(display.as_ref()),
            display,
        }
    }

    pub fn is_null(&self) -> bool {
        self.value.is_null()
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::new(Value::Missing)
    }
}

impl From<Value> for Cell {
    fn from(value: Value) -> Self {
        Self::new(value)
    }
}

/// Typed values into grid rows.
pub fn cells(rows: Vec<Vec<Value>>) -> Vec<Vec<Cell>> {
    rows.into_iter()
        .map(|r| r.into_iter().map(Cell::new).collect())
        .collect()
}

/// Display text of every cell, e.g. for export and snapshots.
pub fn display_rows(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(|c| c.display.to_string()).collect())
        .collect()
}

/// Sortable, resizable column for query/browse grids.
pub fn data_column(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Column {
    Column::new(key, label).sortable().resizable(true)
}

/// Builds the right-click menu for cell `(row, col)`.
pub type CellMenuFn =
    Rc<dyn Fn(PopupMenu, usize, usize, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// Builds the right-click menu for the header of column `col`.
pub type HeaderMenuFn =
    Rc<dyn Fn(PopupMenu, usize, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// Sorts on the server instead of in memory, highest priority first; empty goes back
/// to the default order. Table viewers page through the whole table, so
/// sorting only the loaded page would be wrong.
pub type ServerSortFn = Rc<dyn Fn(Vec<PageSort>, &mut App)>;

/// Every column as delivered, so hidden ones can come back without a reload.
#[derive(Default)]
struct FullData {
    columns: Vec<Column>,
    meta: Vec<ColumnMeta>,
    rows: Vec<Vec<Cell>>,
}

/// Generic row data: column names + typed cells.
#[derive(Default)]
pub struct RowDelegate {
    pub columns: Vec<Column>,
    pub column_meta: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Cell>>,
    /// Identity of each row in `rows`: its position as delivered, so the selection
    /// follows a row when the grid is sorted.
    row_ids: Vec<u64>,
    /// Ids of the selected rows, kept in step by [`sync_selected_rows`]. Menus are built
    /// while the table state is borrowed, so they read the selection from here.
    selected: HashSet<u64>,
    /// The sort in effect, by column key, highest priority first. The table keeps its
    /// own copy for the header arrows; the functions below keep the two in step.
    sort: Vec<PageSort>,
    pub same_value_match: Option<SameValueMatch>,
    pub cell_focused: bool,
    pub cell_menu: Option<CellMenuFn>,
    pub header_menu: Option<HeaderMenuFn>,
    /// When set, sorting asks the server; see [`ServerSortFn`].
    pub server_sort: Option<ServerSortFn>,
    /// Keys of columns the user hid.
    hidden: HashSet<SharedString>,
    full: Option<FullData>,
}

impl RowDelegate {
    /// The rows a menu opened on `row_ix` acts on, in display order: every selected row
    /// when that row is one of them, otherwise that row alone.
    pub fn rows_to_copy(&self, row_ix: usize) -> Vec<Vec<Cell>> {
        let in_selection = self
            .row_ids
            .get(row_ix)
            .is_some_and(|id| self.selected.contains(id));
        if !in_selection {
            return self.rows.get(row_ix).cloned().into_iter().collect();
        }
        self.row_ids
            .iter()
            .zip(&self.rows)
            .filter(|(id, _)| self.selected.contains(id))
            .map(|(_, row)| row.clone())
            .collect()
    }
}

impl RowDelegate {
    /// Bring the rows into `self.sort` order, on the server when it pages the table.
    fn apply_sort(&mut self, cx: &mut Context<TableState<Self>>) {
        if let Some(server_sort) = self.server_sort.clone() {
            // Deferred: the owner may be the one updating this table.
            let sort = self.sort.clone();
            cx.defer(move |cx| server_sort(sort, cx));
            return;
        }
        self.sort_rows();
        if let Some(needle) = self.same_value_match.take()
            && let Some(raw) = self
                .rows
                .get(needle.row_ix)
                .and_then(|row| row.get(needle.col_ix))
        {
            self.same_value_match = same_value::match_from_cell(needle.row_ix, needle.col_ix, raw);
        }
    }

    /// Sort in memory. Ties, and an empty sort, keep the order the rows arrived in.
    fn sort_rows(&mut self) {
        let keys: Vec<(usize, bool)> = self
            .sort
            .iter()
            .filter_map(|s| {
                let col_ix = self.columns.iter().position(|c| c.key == s.column)?;
                Some((col_ix, s.ascending))
            })
            .collect();
        let mut keyed: Vec<_> = mem::take(&mut self.row_ids)
            .into_iter()
            .zip(mem::take(&mut self.rows))
            .collect();
        keyed.sort_by(|(a_id, a), (b_id, b)| {
            keys.iter()
                .map(|&(col_ix, ascending)| {
                    let ord = a[col_ix].value.cmp_for_sort(&b[col_ix].value);
                    if ascending { ord } else { ord.reverse() }
                })
                .find(|ord| ord.is_ne())
                .unwrap_or_else(|| a_id.cmp(b_id))
        });
        (self.row_ids, self.rows) = keyed.into_iter().unzip();
    }
}

impl TableDelegate for RowDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn row_key(&self, row_ix: usize, _: &App) -> Option<SelectionKey> {
        self.row_ids.get(row_ix).copied().map(SelectionKey::from)
    }

    /// The menu of the row strip, and of a row selection opened from the keyboard.
    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        self.copy_row_items(menu, row_ix)
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        self.columns[col_ix].clone()
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let col = self.column(col_ix, cx);
        let meta = self.column_meta.get(col_ix).cloned().unwrap_or_default();
        let header = render_column_header(col_ix, col.name.clone(), meta, window, cx);
        match self.header_menu.clone() {
            Some(f) => header
                .context_menu(move |menu, window, cx| f(menu, col_ix, window, cx))
                .into_any_element(),
            None => header.into_any_element(),
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let cell = self
            .rows
            .get(row_ix)
            .and_then(|row| row.get(col_ix))
            .cloned()
            .unwrap_or_default();
        let highlight = same_value::cell_is_match(col_ix, &cell, self.same_value_match.as_ref());
        let is_null = cell.is_null();
        let display = cell.display;
        let meta = self.column_meta.get(col_ix).cloned().unwrap_or_default();
        let kind = grid_cell_kind(&cell.value, meta.data_type.as_deref(), display.as_ref());
        let cell_size = prefs::table_cell_size(cx);
        let table = cx.weak_entity();
        let cell = render_grid_cell(kind, display, is_null, row_ix, col_ix, window, cx);
        // Fill the kit cell (`relative` + `w(col_width)`). In-flow `bg` chips
        // to the glyphs and drops the kit left pad. Wash sits on this
        // unpadded fill; an inner `table_cell_size` keeps label inset. The
        // kit draws the blue ring after this node.
        let menu_fn = self.cell_menu.clone();
        let el = div()
            .id(("cell", row_ix << 16 | col_ix))
            .absolute()
            .inset_0()
            .when(highlight, |this| this.bg(same_value::wash_color()))
            .child(div().size_full().table_cell_size(cell_size).child(cell));
        el.context_menu(move |menu, window, cx| match &menu_fn {
            Some(f) => f(menu, row_ix, col_ix, window, cx),
            None => match table.upgrade() {
                Some(table) => {
                    let delegate = table.read(cx).delegate();
                    let menu = delegate.copy_value_item(menu, row_ix, col_ix);
                    delegate.copy_row_items(menu, row_ix)
                }
                None => menu,
            },
        })
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.rows[row_ix][col_ix].display.to_string()
    }

    fn move_column(
        &mut self,
        col_ix: usize,
        to_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        if col_ix >= self.columns.len() || to_ix > self.columns.len() {
            return;
        }
        let col = self.columns.remove(col_ix);
        let insert_at = if to_ix > col_ix { to_ix - 1 } else { to_ix };
        self.columns.insert(insert_at, col);
        reorder_column_meta(&mut self.column_meta, col_ix, to_ix);

        for row in &mut self.rows {
            if col_ix >= row.len() {
                continue;
            }
            let cell = row.remove(col_ix);
            let insert_at = insert_at.min(row.len());
            row.insert(insert_at, cell);
        }

        if let Some(needle) = &mut self.same_value_match {
            needle.col_ix = same_value::remap_column(needle.col_ix, col_ix, to_ix);
        }
    }

    /// Header clicks: a plain click sorts by that column, Shift-click adds one.
    fn perform_multi_sort(
        &mut self,
        columns: &[(SharedString, ColumnSort)],
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if !prefs::table_prefs(cx).sortable {
            return;
        }
        self.sort = columns
            .iter()
            .filter(|(_, sort)| *sort != ColumnSort::Default)
            .map(|(key, sort)| PageSort {
                column: key.to_string(),
                ascending: *sort == ColumnSort::Ascending,
            })
            .collect();
        self.apply_sort(cx);
    }
}

/// Replace delegate data and rebuild gpui-kit column layout.
///
/// [`TableState::refresh`] must run after columns change; otherwise `col_groups` stays
/// empty from the initial delegate and body cells never render.
pub fn empty_column_meta(count: usize) -> Vec<ColumnMeta> {
    vec![ColumnMeta::default(); count]
}

pub fn replace_table_data(
    state: &mut TableState<RowDelegate>,
    columns: Vec<Column>,
    rows: Vec<Vec<Cell>>,
    column_meta: Vec<ColumnMeta>,
    cx: &mut Context<TableState<RowDelegate>>,
) {
    // The new rows are other rows, even at the same positions.
    if state.selected_row_count(cx) > 0 {
        state.clear_selection(cx);
    }
    if state.delegate().server_sort.is_none() && !state.delegate().sort.is_empty() {
        clear_sort(state, cx);
    }
    {
        let delegate = state.delegate_mut();
        delegate.selected.clear();
        let column_meta = if column_meta.len() == columns.len() {
            column_meta
        } else {
            empty_column_meta(columns.len())
        };
        delegate.full = Some(FullData {
            columns,
            meta: column_meta,
            rows,
        });
        apply_visibility(delegate);
    }
    refresh_same_value_highlight(state, None, cx);
    state.refresh(cx);
    cx.notify();
}

/// Rebuild the visible columns and rows from the full data, minus hidden columns.
fn apply_visibility(d: &mut RowDelegate) {
    let Some(full) = &d.full else {
        return;
    };
    let mut keep: Vec<usize> = (0..full.columns.len())
        .filter(|&i| !d.hidden.contains(&full.columns[i].key))
        .collect();
    if keep.is_empty() {
        keep = (0..full.columns.len()).collect();
    }
    d.columns = keep.iter().map(|&i| full.columns[i].clone()).collect();
    d.column_meta = keep
        .iter()
        .map(|&i| full.meta.get(i).cloned().unwrap_or_default())
        .collect();
    d.rows = full
        .rows
        .iter()
        .map(|r| {
            keep.iter()
                .map(|&i| r.get(i).cloned().unwrap_or_default())
                .collect()
        })
        .collect();
    d.row_ids = (0..d.rows.len() as u64).collect();
}

/// Copy the table's row selection into its delegate; see [`RowDelegate::rows_to_copy`].
pub fn sync_selected_rows(
    state: &mut TableState<RowDelegate>,
    cx: &mut Context<TableState<RowDelegate>>,
) {
    let rows = state.selected_rows(cx);
    let d = state.delegate_mut();
    d.selected = rows
        .into_iter()
        .filter_map(|ix| d.row_ids.get(ix).copied())
        .collect();
}

/// `(key, name, visible)` for every column, in delivery order.
pub fn column_visibility(d: &RowDelegate) -> Vec<(SharedString, SharedString, bool)> {
    match &d.full {
        Some(full) => full
            .columns
            .iter()
            .map(|c| (c.key.clone(), c.name.clone(), !d.hidden.contains(&c.key)))
            .collect(),
        None => Vec::new(),
    }
}

/// Forget the sort of rows that are being replaced. The table drops its sort marks only
/// for columns that can't be sorted, so they pass through that state.
fn clear_sort(state: &mut TableState<RowDelegate>, cx: &mut Context<TableState<RowDelegate>>) {
    let d = state.delegate_mut();
    d.sort.clear();
    for c in &mut d.columns {
        c.sort = None;
    }
    state.refresh(cx);
}

/// Show or hide a column. The last visible column cannot be hidden. Hiding a column the
/// grid is sorted by takes it out of the sort.
pub fn toggle_column(
    state: &mut TableState<RowDelegate>,
    key: &SharedString,
    cx: &mut Context<TableState<RowDelegate>>,
) {
    {
        let d = state.delegate_mut();
        let mut sort_changed = false;
        if d.hidden.remove(key) {
        } else if d.columns.len() > 1 {
            d.hidden.insert(key.clone());
            let before = d.sort.len();
            d.sort.retain(|s| *key != s.column);
            sort_changed = d.sort.len() != before;
        } else {
            return;
        }
        apply_visibility(d);
        if d.server_sort.is_none() {
            d.sort_rows();
        } else if sort_changed {
            d.apply_sort(cx);
        }
    }
    refresh_same_value_highlight(state, None, cx);
    state.refresh(cx);
    cx.notify();
}

/// Sort by `col_ix` alone from a menu, keeping the header arrows in step.
pub fn sort_column(
    state: &mut TableState<RowDelegate>,
    col_ix: usize,
    ascending: bool,
    window: &mut Window,
    cx: &mut Context<TableState<RowDelegate>>,
) {
    let d = state.delegate_mut();
    let Some(key) = d.columns.get(col_ix).map(|c| c.key.clone()) else {
        return;
    };
    let sort = if ascending {
        ColumnSort::Ascending
    } else {
        ColumnSort::Descending
    };
    d.perform_multi_sort(&[(key, sort)], window, cx);
    // The table takes its sort marks from the columns only in the `multi_sort` builder,
    // so mark this one, rebuild, and unmark: later clicks keep their own marks.
    let mark = |state: &mut TableState<RowDelegate>, sort| {
        if let Some(c) = state.delegate_mut().columns.get_mut(col_ix) {
            c.sort = Some(sort);
        }
    };
    mark(state, sort);
    state.refresh(cx);
    let placeholder = TableState::new(RowDelegate::default(), window, cx);
    *state = mem::replace(state, placeholder).multi_sort(true);
    mark(state, ColumnSort::Default);
    cx.notify();
}

pub fn refresh_same_value_highlight(
    state: &mut TableState<RowDelegate>,
    cell: Option<(usize, usize)>,
    cx: &App,
) {
    let prefs = prefs::table_prefs(cx);
    let enabled = prefs.highlight_same_value && prefs.cell_selectable;
    let focused = state.delegate().cell_focused;
    let cell = cell.or_else(|| state.selected_cell());
    let needle = if enabled && focused {
        cell.and_then(|(row, col)| {
            let raw = state.delegate().rows.get(row)?.get(col)?;
            same_value::match_from_cell(row, col, raw)
        })
    } else {
        None
    };
    state.delegate_mut().same_value_match = needle;
}
