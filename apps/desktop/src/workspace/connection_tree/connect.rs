use gpui_kit::{App, Context, Entity, Window};

use crate::connection::{
    ConnectError, ConnectionEntry, ConnectionId, ConnectionState, EngineKind, OpenedConnection,
    open_connection, opened_into_any,
};

use super::ConnectionTree;
use super::notify;

impl ConnectionTree {
    pub(crate) fn on_connection_row_clicked(
        &mut self,
        conn_id: &ConnectionId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn_ent) = self.entry(conn_id, cx) else {
            return;
        };
        self.selected_connection = Some(conn_id.clone());
        self.selected_object = None;
        self.content_rail_expanded = true;

        match conn_ent.read(cx).state {
            ConnectionState::Connecting => return,
            ConnectionState::Connected(_) => {
                // Already open: just show its catalog. Tabs stay as they are.
                self.set_connection_expanded(conn_id, true, cx);
                cx.notify();
                return;
            }
            ConnectionState::Disconnected | ConnectionState::Failed(_) => {}
        }

        let config = conn_ent.read(cx).config.clone();
        self.bump_object_list_epoch(cx);
        conn_ent.update(cx, |e, cx| {
            e.state = ConnectionState::Connecting;
            cx.notify();
        });
        cx.notify();

        let tree = cx.entity().clone();
        let pending_id = conn_id.clone();
        let conn_label = conn_ent.read(cx).label.clone();
        let conn_engine = config.engine();
        let task = open_connection(config, cx);

        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|app| {
                finish_connection_open(
                    result,
                    conn_ent,
                    tree,
                    pending_id,
                    conn_label,
                    conn_engine,
                    app,
                );
            });
        })
        .detach();
    }
}

pub(super) fn finish_connection_open(
    result: Result<OpenedConnection, ConnectError>,
    conn_ent: Entity<ConnectionEntry>,
    tree: Entity<ConnectionTree>,
    pending_id: ConnectionId,
    conn_label: String,
    conn_engine: EngineKind,
    app: &mut App,
) {
    let mut tray_fail: Option<(String, String, String)> = None;
    conn_ent.update(app, |entry, ecx| {
        match result {
            Ok(opened) => {
                entry.state = ConnectionState::Connected(opened_into_any(opened, ecx));
            }
            Err(err) => {
                log::warn!(
                    "connection failed: label=\"{}\" engine={} error={:#}",
                    conn_label,
                    conn_engine.short_label(),
                    err
                );
                entry.state = ConnectionState::Failed(err.clone());
                tray_fail = Some((
                    conn_label.clone(),
                    conn_engine.short_label().to_string(),
                    format!("{err:#}"),
                ));
            }
        }
        ecx.notify();
    });
    if let Some((l, e, d)) = tray_fail {
        notify::push_connection_failure(app, l, e, d);
    }
    tree.update(app, |tree, ecx| {
        if matches!(conn_ent.read(ecx).state, ConnectionState::Connected(_)) {
            tree.set_connection_expanded(&pending_id, true, ecx);
            tree.pending_open_connection = Some(pending_id);
        }
        ecx.notify();
    });
}
