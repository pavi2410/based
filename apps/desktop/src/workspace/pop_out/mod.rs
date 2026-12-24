//! Pop a docked tab into a new OS window reusing the same panel [`Entity`], so UI state stays shared.
//!
//! - At most **one** pop-out window per panel (`EntityId`); choosing the menu again focuses the
//!   existing window. The docked tab **stays** — both views render the same entity (mirror), not a move.
//! - When the **main** workspace window closes, all pop-outs are closed so the process isn't left with
//!   orphan windows holding references into a torn-down workspace.
//! - Blanket [`PopOutWindowTitle`] impls for all engine panels live in `impls`.

mod impls;

use std::collections::HashMap;

use gpui_kit::component::{
    Placement, Theme,
    dock::Panel,
    menu::{PopupMenu, PopupMenuItem},
};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub(crate) use gpui_kit::component::dock::PanelControl;

use super::dock_utils::{center_panel_by_id, center_tab_group_count};
use crate::app::shell::{APP_NAME, identified_window_options, titled_titlebar};
use crate::app::window_slot::{WindowSlot, activate};
use crate::bindings::{
    CloseAllTabs, CloseCleanTabs, CloseOtherTabs, CloseTab, CloseTabsLeft, CloseTabsRight, PinTab,
    SplitPaneBottom, SplitPaneLeft, SplitPaneRight, SplitPaneTop,
};
use crate::workspace::tabs::{CloseScope, Workspaces};

/// Human-readable OS window title for a popped-out panel.
pub trait PopOutWindowTitle: Panel {
    fn pop_out_window_title(&mut self, _window: &mut Window, _cx: &mut App) -> String {
        self.panel_name().to_string()
    }
}

/// A panel shown in a window of its own, and the workspace window it belongs to.
struct PopOut {
    window: WindowSlot,
    owner: WindowId,
}

/// Tracks pop-out windows by panel (for de-duplication, and to close them with
/// the workspace window they came from).
pub struct PopOutManager {
    windows: HashMap<EntityId, PopOut>,
}

impl Global for PopOutManager {}

impl PopOutManager {
    pub fn init(cx: &mut App) {
        cx.set_global(Self {
            windows: HashMap::new(),
        });
    }

    /// `closed` went away: forget it if it was a pop-out, and close the pop-outs
    /// of a workspace window.
    pub fn on_window_closed(closed: WindowId, cx: &mut App) {
        let orphans: Vec<AnyWindowHandle> = PopOutManager::update_global(cx, |m, _| {
            let orphans = m
                .windows
                .values()
                .filter(|p| p.owner == closed)
                .filter_map(|p| p.window.handle())
                .collect();
            m.windows
                .retain(|_, p| p.owner != closed && !p.window.is_window(closed));
            orphans
        });
        for handle in orphans {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

fn is_tab_pinned(panel_id: EntityId, cx: &App) -> bool {
    Workspaces::tabs_for_panel(panel_id, cx)
        .and_then(|tm| tm.read(cx).tab_for_panel_id(panel_id).map(|t| t.pinned))
        .unwrap_or(false)
}

fn can_close_center_pane(panel_id: EntityId, cx: &App) -> bool {
    let Some(dock) = Workspaces::dock_for_panel(panel_id, cx) else {
        return false;
    };
    let dock = dock.read(cx);
    if center_tab_group_count(dock) <= 1 {
        return false;
    }
    center_panel_by_id(dock, panel_id, cx).is_some()
}

/// Append tab commands and "Open in new window" to the tab ⋮ menu.
///
/// Pass the panel as `&self` — do not call `cx.entity().read(cx)` here: `dropdown_menu` runs inside
/// `Entity::update`, and reading the same entity would panic.
pub fn append_pop_out_to_panel_menu<T: Panel + PopOutWindowTitle + 'static>(
    menu: PopupMenu,
    _panel: &T,
    cx: &mut Context<T>,
) -> PopupMenu {
    let weak = cx.entity().downgrade();
    let panel_id = cx.entity().entity_id();
    let pinned = is_tab_pinned(panel_id, cx);
    // Do not read this panel's Entity or Workspace here — `dropdown_menu` runs inside
    // `Entity::update` and re-reading those entities would panic.
    let close_disabled = pinned;
    let close_pane_disabled = !can_close_center_pane(panel_id, cx);

    menu
        // ── This tab ──────────────────────────────────────────────────────────
        .item(
            PopupMenuItem::new("Close Tab")
                .action(CloseTab.boxed_clone())
                .disabled(close_disabled)
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_tabs(CloseScope::Tab(panel_id), window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(if pinned { "Unpin Tab" } else { "Pin Tab" })
                .action(PinTab.boxed_clone())
                .on_click(move |_ev, _window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.toggle_pin_tab(panel_id, cx);
                    });
                }),
        )
        .separator()
        // ── Bulk close ──────────────────────────────────────────────────────
        .item(
            PopupMenuItem::new("Close Others")
                .action(CloseOtherTabs.boxed_clone())
                .danger()
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_tabs(CloseScope::Others(panel_id), window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Close Tabs to the Left")
                .action(CloseTabsLeft.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_tabs(CloseScope::Left(panel_id), window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Close Tabs to the Right")
                .action(CloseTabsRight.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_tabs(CloseScope::Right(panel_id), window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Close All")
                .action(CloseAllTabs.boxed_clone())
                .danger()
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_tabs(CloseScope::All, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Close Clean")
                .action(CloseCleanTabs.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_tabs(CloseScope::Clean, window, cx);
                    });
                }),
        )
        .separator()
        // ── Pane ──────────────────────────────────────────────────────────────
        .item(
            PopupMenuItem::new("Close Pane")
                .disabled(close_pane_disabled)
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.close_center_pane(panel_id, window, cx);
                    });
                }),
        )
        .separator()
        // ── Split ─────────────────────────────────────────────────────────────
        .item(
            PopupMenuItem::new("Split Left")
                .action(SplitPaneLeft.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.split_center_pane(Placement::Left, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Split Right")
                .action(SplitPaneRight.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.split_center_pane(Placement::Right, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Split Top")
                .action(SplitPaneTop.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.split_center_pane(Placement::Top, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Split Bottom")
                .action(SplitPaneBottom.boxed_clone())
                .on_click(move |_ev, window, app| {
                    let Some(workspace) = Workspaces::for_panel(panel_id, app) else {
                        return;
                    };
                    workspace.update(app, |ws, cx| {
                        ws.split_center_pane(Placement::Bottom, window, cx);
                    });
                }),
        )
        .separator()
        // ── Window ────────────────────────────────────────────────────────────
        .item(
            PopupMenuItem::new("Open in New Window").on_click(move |_ev, src_window, app| {
                let Some(ent) = weak.upgrade() else {
                    return;
                };
                let panel_id = ent.entity_id();

                if let Some(existing) = PopOutManager::global(app).windows.get(&panel_id) {
                    if let Some(handle) = existing.window.handle() {
                        activate(handle, app);
                    }
                    return;
                }
                let Some(owner) = Workspaces::window_for_panel(panel_id, app) else {
                    return;
                };

                let title_for_window = ent.update(app, |panel, cx| {
                    format!(
                        "{} — {}",
                        panel.pop_out_window_title(src_window, cx),
                        APP_NAME
                    )
                });
                let origin = {
                    let b = src_window.bounds();
                    b.origin + point(px(48.0), px(48.0))
                };
                let pop_bounds = Bounds {
                    origin,
                    size: size(px(960.0), px(640.0)),
                };
                let opening = gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(pop_bounds)),
                        titlebar: Some(titled_titlebar(title_for_window.clone())),
                        ..identified_window_options()
                    },
                    app,
                    move |win, cx| {
                        let handle = win.window_handle();
                        PopOutManager::update_global(cx, |m, _| {
                            if let Some(pop_out) = m.windows.get_mut(&panel_id) {
                                pop_out.window.set_open(handle);
                            }
                        });
                        Theme::change(Theme::global(cx).mode, Some(win), cx);
                        win.set_window_title(&title_for_window);
                        ent.clone()
                    },
                );
                let task = app.spawn(async move |cx| {
                    if let Err(err) = opening.await {
                        log::warn!("pop-out window: {err:#}");
                        cx.update(|cx| {
                            PopOutManager::update_global(cx, |m, _| m.windows.remove(&panel_id))
                        });
                    }
                });
                PopOutManager::update_global(app, |m, _| {
                    let window = WindowSlot::Opening(task);
                    m.windows.insert(panel_id, PopOut { window, owner });
                });
            }),
        )
}

#[macro_export]
macro_rules! based_panel_dropdown {
    ($menu:expr, $panel:expr, $cx:expr) => {
        $crate::workspace::pop_out::append_pop_out_to_panel_menu($menu, $panel, $cx)
    };
}

/// Behavior half of a Based dock panel (`BasePanel`): stable name, no close, no zoom.
#[macro_export]
macro_rules! based_panel_behavior {
    ($name:expr) => {
        fn panel_name(&self) -> &'static str {
            $name
        }

        fn closable(&self, _: &gpui_kit::App) -> bool {
            false
        }

        fn zoomable(&self, _: &gpui_kit::App) -> bool {
            false
        }
    };
}

/// Presentation half: dock tab label (via `title`) and no zoom control.
#[macro_export]
macro_rules! based_panel_tab_chrome {
    () => {
        fn tab_name(&self, _: &gpui_kit::App) -> Option<gpui_kit::SharedString> {
            None
        }

        fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            $crate::workspace::tabs::render_strip_tab(
                self.tab_label.clone(),
                false,
                cx.entity().entity_id(),
                cx,
            )
        }

        fn zoom_control(
            &self,
            _: &gpui_kit::App,
        ) -> Option<$crate::workspace::pop_out::PanelControl> {
            None
        }
    };
    (dirty) => {
        fn tab_name(&self, _: &gpui_kit::App) -> Option<gpui_kit::SharedString> {
            None
        }

        fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            $crate::workspace::tabs::render_strip_tab(
                self.tab_label.clone(),
                self.dirty,
                cx.entity().entity_id(),
                cx,
            )
        }

        fn zoom_control(
            &self,
            _: &gpui_kit::App,
        ) -> Option<$crate::workspace::pop_out::PanelControl> {
            None
        }
    };
}
