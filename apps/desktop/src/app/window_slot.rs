//! A window that is tracked so it opens only once.

use std::mem;

use gpui_kit::{AnyWindowHandle, App, Task, WindowId};

/// Windows open asynchronously, so a tracked window is first requested, then open.
pub enum WindowSlot {
    /// Requested. Dropping the task cancels the request.
    Opening(Task<()>),
    Open(AnyWindowHandle),
}

impl WindowSlot {
    /// The window exists now. Call from its build closure.
    pub fn set_open(&mut self, handle: AnyWindowHandle) {
        if let Self::Opening(task) = mem::replace(self, Self::Open(handle)) {
            // This runs inside the task: let it finish instead of cancelling it.
            task.detach();
        }
    }

    pub fn handle(&self) -> Option<AnyWindowHandle> {
        match self {
            Self::Opening(_) => None,
            Self::Open(handle) => Some(*handle),
        }
    }

    pub fn is_window(&self, window: WindowId) -> bool {
        self.handle().is_some_and(|h| h.window_id() == window)
    }
}

/// Bring `handle` to the front.
pub fn activate(handle: AnyWindowHandle, cx: &mut App) {
    let _ = handle.update(cx, |_, window, _| window.activate_window());
}
