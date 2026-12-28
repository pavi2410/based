//! Opens files dropped on a workspace window from the file manager.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Context, DragMoveEvent, ExternalPaths,
    FontWeight, IntoElement, Render, SharedString, Window, WindowId, div, linear_color_stop,
    linear_gradient, point, prelude::*, pulsating_between, px, white,
};

use crate::app::open_file::open_files_in;
use crate::app::prefs;
use crate::connection::EngineKind;
use crate::widgets::{engine_icon, motion};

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

fn render_zone(files: &[PathBuf], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let blue = theme.blue;
    let frame = div()
        .absolute()
        .inset(px(14.0))
        .rounded(px(18.0))
        .border_2()
        .border_dashed()
        .border_color(blue)
        .bg(linear_gradient(
            180.0,
            linear_color_stop(blue.opacity(0.16), 0.0),
            linear_color_stop(blue.opacity(0.03), 1.0),
        ))
        .with_animation(
            "file-drop-frame",
            Animation::new(Duration::from_millis(1800))
                .repeat()
                .with_easing(pulsating_between(0.55, 1.0)),
            |frame, t| frame.opacity(t),
        );
    let title = div()
        .text_2xl()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child("Drop to open");
    let hint = div()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child("SQLite databases connect right in this window");

    div()
        .size_full()
        .relative()
        .bg(theme.background)
        .child(frame)
        .child(
            v_flex()
                .relative()
                .size_full()
                .items_center()
                .justify_center()
                .child(render_tile(files.len(), cx))
                .child(
                    v_flex()
                        .pt(px(24.0))
                        .items_center()
                        .gap(px(6.0))
                        .child(motion::rise_in("file-drop-title", 1, title))
                        .child(motion::rise_in("file-drop-hint", 2, hint)),
                )
                .child(div().pt(px(20.0)).child(motion::rise_in(
                    "file-drop-names",
                    3,
                    render_names(files, cx),
                ))),
        )
        .with_animation(
            "file-drop-zone",
            Animation::new(Duration::from_millis(140)),
            |zone, t| zone.opacity(t),
        )
        .into_any_element()
}

/// The SQLite mark on a card, with more cards behind it for more files. White in
/// dark themes too: the mark's feather is nearly black.
fn render_tile(files: usize, cx: &App) -> impl IntoElement {
    const SIZE: f32 = 96.0;
    let blue = cx.theme().blue;
    let border = blue.opacity(0.3);
    let glow = BoxShadow {
        color: blue.opacity(0.4),
        offset: point(px(0.0), px(14.0)),
        blur_radius: px(44.0),
        spread_radius: px(-4.0),
        inset: false,
    };
    let behind = |depth: f32| {
        div()
            .absolute()
            .top(px(-9.0 * depth))
            .left(px(9.0 * depth))
            .right(px(9.0 * depth))
            .h(px(SIZE / 2.0))
            .rounded(px(20.0))
            .border_1()
            .border_color(border)
            .bg(white().blend(blue.opacity(0.08 * depth)))
    };
    div()
        .relative()
        .size(px(SIZE))
        .when(files > 2, |tile| tile.child(behind(2.0)))
        .when(files > 1, |tile| tile.child(behind(1.0)))
        .child(
            h_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .rounded(px(24.0))
                .border_1()
                .border_color(border)
                .bg(white())
                .shadow(vec![glow])
                .child(engine_icon(EngineKind::SQLite).size(px(52.0))),
        )
        .with_animation("file-drop-tile", motion::spring_animation(), |tile, t| {
            tile.top(px((1.0 - t) * 28.0))
        })
}

fn render_names(files: &[PathBuf], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let chip = |text: SharedString| {
        div()
            .max_w(px(240.0))
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_xs()
            .text_color(theme.popover_foreground)
            .truncate()
            .child(text)
    };
    let names = files.iter().take(MAX_NAMES).map(|path| {
        let name = path.file_name().unwrap_or(path.as_os_str());
        chip(name.to_string_lossy().into_owned().into())
    });
    h_flex()
        .gap(px(8.0))
        .font_family(prefs::code_font_family(cx))
        .children(names)
        .when(files.len() > MAX_NAMES, |row| {
            row.child(chip(format!("+{} more", files.len() - MAX_NAMES).into()))
        })
}
