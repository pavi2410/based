//! Read/drive API over a data viewer page, for tests and inspection.

use gpui_kit::{App, Context};

use super::data_viewer::DataViewerPanel;
use crate::widgets::virtual_table::display_rows;

/// What the grid and pager currently show.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PageSnapshot {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total: u64,
    pub offset: u64,
    pub page_size: u64,
    pub loading: bool,
}

use crate::widgets::virtual_table::{RowDelegate, toggle_column};
use gpui_kit::component::table::TableState;

impl DataViewerPanel {
    pub fn page_snapshot(&self, cx: &App) -> PageSnapshot {
        let grid = self.table.read(cx).delegate();
        PageSnapshot {
            columns: grid.columns.iter().map(|c| c.key.to_string()).collect(),
            rows: display_rows(&grid.rows),
            total: self.total_rows(),
            offset: self.offset,
            page_size: self.page_size,
            loading: self.is_loading(),
        }
    }

    /// Jump to a 1-based page, as the pager does.
    pub fn show_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.go_to_page(page, cx);
    }

    /// Hide or show a column, as the Columns menu does.
    pub fn toggle_column_by_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let key = gpui_kit::SharedString::from(key.to_string());
        self.table.update(cx, |t, cx| toggle_column(t, &key, cx));
    }

    /// The grid, for driving it as the user would (sorting, selecting).
    pub fn table_state(&self) -> gpui_kit::Entity<TableState<RowDelegate>> {
        self.table.clone()
    }
}
