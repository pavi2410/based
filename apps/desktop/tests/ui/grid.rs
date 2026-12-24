//! The shared result grid on its own: selection, sorting and what copying takes.

use based_core::Value;
use based_desktop::widgets::data_table::configure_row_table;
use based_desktop::widgets::virtual_table::{
    Cell, RowDelegate, data_column, replace_table_data, sort_column,
};
use gpui_kit::component::table::TableState;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext};

use crate::common::{open_workspace, settle};

/// A grid of integer rows, one column per entry of a row.
fn open_grid(
    cx: &mut TestAppContext,
    rows: &[&[i64]],
) -> (AnyWindowHandle, Entity<TableState<RowDelegate>>) {
    let (win, _ws) = open_workspace(cx);
    let table = cx
        .update_window(win, |_, window, cx| {
            cx.new(|cx| configure_row_table(RowDelegate::default(), window, cx))
        })
        .unwrap();
    let columns = (0..rows[0].len())
        .map(|i| data_column(format!("c{i}"), format!("c{i}")))
        .collect();
    let cells = rows
        .iter()
        .map(|r| r.iter().map(|n| Cell::new(Value::Int(*n))).collect())
        .collect();
    table.update(cx, |t, cx| {
        replace_table_data(t, columns, cells, vec![], cx)
    });
    (win, table)
}

fn first_column(rows: &[Vec<Cell>]) -> Vec<String> {
    rows.iter().map(|r| r[0].display.to_string()).collect()
}

#[gpui_kit::test]
fn the_selection_follows_its_rows_through_a_sort(cx: &mut TestAppContext) {
    let (win, table) = open_grid(cx, &[&[3], &[1], &[2]]);
    table.update(cx, |t, cx| t.set_selected_rows([0, 2], cx));
    settle(cx);
    cx.update_window(win, |_, window, cx| {
        table.update(cx, |t, cx| sort_column(t, 0, true, window, cx));
    })
    .unwrap();
    settle(cx);
    table.read_with(cx, |t, cx| {
        let grid = t.delegate();
        assert_eq!(first_column(&grid.rows), ["1", "2", "3"]);
        assert_eq!(t.selected_rows(cx), [1, 2]);
        assert_eq!(first_column(&grid.rows_to_copy(1)), ["2", "3"]);
        assert_eq!(first_column(&grid.rows_to_copy(0)), ["1"]);
    });
}

#[gpui_kit::test]
fn a_menu_sort_replaces_the_sort_in_effect(cx: &mut TestAppContext) {
    let (win, table) = open_grid(cx, &[&[1, 2], &[2, 1], &[3, 3]]);
    let sort = |col, ascending, cx: &mut TestAppContext| {
        cx.update_window(win, |_, window, cx| {
            table.update(cx, |t, cx| sort_column(t, col, ascending, window, cx));
        })
        .unwrap();
        settle(cx);
        table.read_with(cx, |t, _| first_column(&t.delegate().rows))
    };
    assert_eq!(sort(0, false, cx), ["3", "2", "1"]);
    assert_eq!(sort(1, true, cx), ["2", "1", "3"]);
}
