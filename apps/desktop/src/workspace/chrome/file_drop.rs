//! Opens files dropped on a workspace window from the file manager.

use std::path::PathBuf;

use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::{
    App, Context, DragMoveEvent, ExternalPaths, FontWeight, IntoElement, Render, Window, WindowId,
    div, prelude::*, px,
};

use crate::app::open_file::open_files_in;
use crate::connection::EngineKind;
use crate::widgets::engine_icon;

/// How many dragged files are named.
const MAX_NAMES: usize = 3;

/// A layer over the window that takes dropped files. It stays invisible and lets
/// every mouse event through until files are dragged over it.
pub struct FileDropZone {
    window: WindowId,
    /// The files being dragged over the window.
    dragged: Vec<PathBuf>,
}

impl FileDropZone {
    pub fn new(window: WindowId) -> Self {
        Self {
            window,
            dragged: Vec::new(),
        }
    }
}

impl Render for FileDropZone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Files dragged back out of the window end the drag without an event here.
        if !cx.has_active_drag() {
            self.dragged.clear();
        }
        div()
            .absolute()
            .inset_0()
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if this.dragged.is_empty() {
                        this.dragged = event.drag(cx).paths().to_vec();
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                this.dragged.clear();
                open_files_in(this.window, files.paths().to_vec(), cx).detach();
                cx.notify();
            }))
            .when(!self.dragged.is_empty(), |layer| {
                layer.child(render_zone(&self.dragged, cx))
            })
    }
}

fn render_zone(files: &[PathBuf], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div().size_full().p(px(12.0)).bg(theme.background).child(
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .rounded(theme.radius)
            .border_2()
            .border_dashed()
            .border_color(theme.blue)
            .bg(theme.blue.opacity(0.05))
            .child(engine_icon(EngineKind::SQLite).size(px(32.0)))
            .child(
                div()
                    .pt(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child("Drop to open"),
            )
            .child(
                div()
                    .pt(px(2.0))
                    .max_w(px(560.0))
                    .truncate()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(names(files)),
            ),
    )
}

/// "a.db, b.db, c.db and 2 more"
fn names(files: &[PathBuf]) -> String {
    let named: Vec<_> = files
        .iter()
        .take(MAX_NAMES)
        .map(|path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        })
        .collect();
    let mut text = named.join(", ");
    if files.len() > MAX_NAMES {
        text.push_str(&format!(" and {} more", files.len() - MAX_NAMES));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_of_files_is_cut_short() {
        let files: Vec<PathBuf> = ["/x/a.db", "b.db", "c.db", "d.db", "e.db"]
            .map(PathBuf::from)
            .to_vec();
        assert_eq!(names(&files[..1]), "a.db");
        assert_eq!(names(&files), "a.db, b.db, c.db and 2 more");
    }
}
