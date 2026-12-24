//! Single-instance tracking for the App's auxiliary chrome windows (Settings, About).
//!
//! Mirrors the dedupe-and-focus pattern in [`crate::workspace::pop_out::PopOutManager`]
//! but keyed by [`AuxKind`] instead of a panel `EntityId`. Re-invoking
//! `open_settings` / `open_about` focuses the existing window rather than
//! opening a duplicate.
//!
//! Lifecycle:
//! - [`AuxWindows::open`] focuses the window if it is open, does nothing while it
//!   is opening, and otherwise requests it.
//! - The global `cx.on_window_closed` listener in `main.rs` calls
//!   [`AuxWindows::on_window_closed`] to clear stale entries.
//! - When the main workspace window closes, [`PopOutManager::on_any_window_closed`]
//!   calls [`AuxWindows::close_all`] to cascade-close Settings + About before
//!   `cx.quit()`, matching the pop-out window behavior.

use std::collections::HashMap;
use std::mem;

use gpui_kit::{
    AnyWindowHandle, App, BorrowAppContext, Entity, Global, Render, Window, WindowId, WindowOptions,
};

use super::window_slot::{WindowSlot, activate};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum AuxKind {
    Settings,
    About,
}

#[derive(Default)]
pub struct AuxWindows {
    windows: HashMap<AuxKind, WindowSlot>,
}

impl Global for AuxWindows {}

impl AuxWindows {
    pub fn init(cx: &mut App) {
        cx.set_global(Self::default());
    }

    /// Open the window for `kind`, or focus the one already open.
    pub fn open<V: Render>(
        kind: AuxKind,
        options: WindowOptions,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) {
        if let Some(slot) = cx.global::<Self>().windows.get(&kind) {
            if let Some(handle) = slot.handle() {
                activate(handle, cx);
            }
            return;
        }
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            let handle = window.window_handle();
            cx.update_global(|m: &mut Self, _| {
                if let Some(slot) = m.windows.get_mut(&kind) {
                    slot.set_open(handle);
                }
            });
            build(window, cx)
        });
        let task = cx.spawn(async move |cx| {
            if let Err(err) = opening.await {
                log::warn!("{kind:?} window: {err:#}");
                cx.update(|cx| cx.update_global(|m: &mut Self, _| m.windows.remove(&kind)));
            }
        });
        cx.update_global(|m: &mut Self, _| {
            m.windows.insert(kind, WindowSlot::Opening(task));
        });
    }

    /// Drop any entries whose handle matches `closed`. Called for every window close.
    pub fn on_window_closed(closed: WindowId, cx: &mut App) {
        cx.update_global(|m: &mut Self, _| {
            m.windows.retain(|_, slot| !slot.is_window(closed));
        });
    }

    /// Close every tracked aux window. Called from `PopOutManager::on_any_window_closed`
    /// when the main workspace window closes, before `cx.quit()`.
    pub fn close_all(cx: &mut App) {
        let windows = cx.update_global(|m: &mut Self, _| mem::take(&mut m.windows));
        let handles: Vec<AnyWindowHandle> =
            windows.values().filter_map(WindowSlot::handle).collect();
        for h in handles {
            let _ = h.update(cx, |_, window, _| window.remove_window());
        }
    }
}
