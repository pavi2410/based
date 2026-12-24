//! Copy items for the right-click menus of result grids.

use gpui_kit::component::Icon;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, ClipboardItem};

use crate::widgets::export;
use crate::widgets::virtual_table::RowDelegate;

/// A menu item that puts `text()` on the clipboard; the text is built on click.
fn copy_item(label: String, text: impl Fn() -> String + 'static) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .icon(Icon::empty().path("icons/copy.svg"))
        .on_click(move |_, _, cx: &mut App| {
            cx.write_to_clipboard(ClipboardItem::new_string(text()));
        })
}

impl RowDelegate {
    /// "Copy Value" for the cell, as the grid shows it.
    pub fn copy_value_item(&self, menu: PopupMenu, row_ix: usize, col_ix: usize) -> PopupMenu {
        let Some(cell) = self.rows.get(row_ix).and_then(|row| row.get(col_ix)) else {
            return menu;
        };
        let text = cell.display.clone();
        menu.item(copy_item("Copy Value".into(), move || text.to_string()))
    }

    /// "Copy Row" as TSV and JSON, or "Copy N Rows" on a multiple selection.
    ///
    /// The rows are taken when the menu opens, so a reload behind it can't swap them.
    pub fn copy_row_items(&self, menu: PopupMenu, row_ix: usize) -> PopupMenu {
        let rows = self.rows_to_copy(row_ix);
        let what = match rows.len() {
            0 => return menu,
            1 => "Copy Row".to_string(),
            n => format!("Copy {n} Rows"),
        };
        let headers: Vec<String> = self.columns.iter().map(|c| c.key.to_string()).collect();
        let tsv_rows = rows.clone();
        menu.item(copy_item(format!("{what} (TSV)"), move || {
            export::to_tsv(&tsv_rows)
        }))
        .item(copy_item(format!("{what} (JSON)"), move || {
            match rows.as_slice() {
                [row] => export::row_to_json(&headers, row),
                rows => export::to_json(&headers, rows),
            }
        }))
    }
}
