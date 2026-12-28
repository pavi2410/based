//! Opens files dropped on a workspace window from the file manager.

use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::{
    App, ExternalPaths, InteractiveElement, IntoElement, ParentElement, Styled, WindowId, div,
};

use crate::app::open_file::open_files_in;

/// An invisible layer over `window` that takes dropped files, with a hint that
/// shows while they hover. It lets every other mouse event through.
pub fn render_file_drop(window: WindowId, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .absolute()
        .inset_0()
        .on_drop(move |files: &ExternalPaths, _, cx| {
            open_files_in(window, files.paths().to_vec(), cx).detach();
        })
        .child(
            v_flex()
                .invisible()
                .drag_over::<ExternalPaths>(|hint, _, _, _| hint.visible())
                .size_full()
                .items_center()
                .justify_center()
                .bg(theme.background.opacity(0.6))
                .child(
                    div()
                        .px_4()
                        .py_3()
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .rounded_lg()
                        .shadow_lg()
                        .text_color(theme.popover_foreground)
                        .child("Drop SQLite files to open them"),
                ),
        )
}
