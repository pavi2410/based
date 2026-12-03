use gpui_kit::{Context, Window};

use crate::connection::{AnyConnection, ConnectionId};
use crate::workspace::Workspaces;
use crate::workspace::tabs::inbox;

use super::ConnectionTree;

impl ConnectionTree {
    /// A connection just opened: show its catalog and ask the workspace for a first
    /// tab to work in. Open tabs are never replaced; restored tabs waiting on this
    /// connection come back on their own instead.
    pub(crate) fn open_connected_workspace(
        &mut self,
        conn_id: &ConnectionId,
        ac: &AnyConnection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.entry(conn_id, cx).is_none() {
            return;
        }
        let conn_id = conn_id.clone();

        self.selected_connection = Some(conn_id.clone());
        self.selected_object = None;
        self.set_connection_expanded(&conn_id, true, cx);
        self.load_objects_for_connection(&conn_id, ac.clone(), cx);

        // This tree's own window: connects finish in the background, maybe while
        // another window has focus.
        let Some(window) = Workspaces::window_with_registry(&self.registry, cx) else {
            return;
        };
        let Some(ws) = Workspaces::for_window_id(window, cx) else {
            return;
        };
        if ws.read(cx).should_preserve_restored_tabs(&conn_id) {
            ws.update(cx, |_, cx| cx.notify());
            return;
        }
        inbox::connection_opened(window, conn_id, cx);
    }
}
