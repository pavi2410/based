// Sidebar connection list + object browser (extracted from workspace).

use std::collections::HashMap;
use std::mem;

use gpui_kit::component::{
    h_flex,
    input::{InputEvent, InputState},
    list::ListState,
};
use gpui_kit::{
    App, Context, Entity, EventEmitter, Focusable, IntoElement, Render, Window, prelude::*,
};

use crate::connection::registry::{ConnectionRegistry, RegistryEvent};
use crate::connection::{
    AnyConnection, ConnectionEntry, ConnectionId, ConnectionState, EngineKind,
};

use super::notify;
use crate::connection::close_any_connection;
use crate::workspace::TabSpec;

mod browser_list;
mod connect;
mod connection_header;
mod connection_list;
mod content_rail;
mod context_menu;
mod database;
mod icon_rail;
mod object_list;
mod open_workspace;
mod schema_load;
#[cfg(any(test, feature = "test-support"))]
mod snapshot;
mod types;

pub(crate) use context_menu::connection_actions_menu;
pub(crate) use icon_rail::ICON_RAIL_WIDTH;
#[cfg(any(test, feature = "test-support"))]
pub use snapshot::CatalogSnapshot;
pub use types::{DbObject, ObjectKind, TreeEvent};

use types::ConnState;

pub struct ConnectionTree {
    pub registry: Entity<ConnectionRegistry>,
    conn_states: HashMap<ConnectionId, ConnState>,
    /// Held by id: the registry reorders (project connections sort first) on reload.
    pub(crate) selected_connection: Option<ConnectionId>,
    pub(crate) selected_object: Option<String>,
    pub(crate) browser_list: Option<Entity<ListState<browser_list::BrowserListDelegate>>>,
    object_list_epoch: u64,
    pending_open_connection: Option<ConnectionId>,
    pub(crate) catalog_search_open: bool,
    pub(crate) queries_search_open: bool,
    pub(crate) catalog_collapsed: bool,
    pub(crate) queries_collapsed: bool,
    pub(crate) catalog_search: Option<Entity<InputState>>,
    pub(crate) queries_search: Option<Entity<InputState>>,
    pub(crate) content_rail_expanded: bool,
}

impl ConnectionTree {
    pub(crate) fn queue_open_connected(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        if self.entry(conn_id, cx).is_none() {
            return;
        }
        self.selected_connection = Some(conn_id.clone());
        self.content_rail_expanded = true;
        self.pending_open_connection = Some(conn_id.clone());
        cx.notify();
    }

    /// Show a connected entry's catalog and open its first tab now. Unlike
    /// [`Self::queue_open_connected`], this works while the sidebar is hidden and
    /// the tree doesn't render.
    pub(crate) fn show_connected(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(conn_id, cx) else {
            return;
        };
        let ConnectionState::Connected(ac) = &entry.read(cx).state else {
            return;
        };
        let ac = ac.clone();
        self.content_rail_expanded = true;
        self.open_connected_workspace(conn_id, &ac, cx);
        cx.notify();
    }

    /// Switch the sidebar to `conn_id`. Tabs stay as they are.
    pub(crate) fn select_connection(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        self.selected_connection = Some(conn_id.clone());
        self.selected_object = None;
        self.content_rail_expanded = true;
        cx.notify();
    }

    /// The live registry entry for `id`, wherever it sits in the list now.
    pub(crate) fn entry(&self, id: &ConnectionId, cx: &App) -> Option<Entity<ConnectionEntry>> {
        self.registry.read(cx).get(id, cx).cloned()
    }

    pub(crate) fn is_selected(&self, id: &ConnectionId) -> bool {
        self.selected_connection.as_ref() == Some(id)
    }

    pub fn new(registry: Entity<ConnectionRegistry>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&registry, |this, _, event, cx| match event {
            RegistryEvent::Added(id) => {
                this.conn_states.entry(id.clone()).or_default();
                cx.notify();
            }
            RegistryEvent::Removed(id) => {
                this.conn_states.remove(id);
                if this.pending_open_connection.as_ref() == Some(id) {
                    this.pending_open_connection = None;
                }
                if this.is_selected(id) {
                    this.selected_connection = None;
                    this.selected_object = None;
                    this.content_rail_expanded = false;
                }
                this.bump_object_list_epoch(cx);
                cx.notify();
            }
        })
        .detach();

        let conn_states = registry
            .read(cx)
            .connections()
            .iter()
            .map(|ent| (ent.read(cx).id.clone(), ConnState::default()))
            .collect();

        Self {
            registry,
            conn_states,
            selected_connection: None,
            selected_object: None,
            browser_list: None,
            object_list_epoch: 0,
            pending_open_connection: None,
            catalog_search_open: false,
            queries_search_open: false,
            catalog_collapsed: false,
            queries_collapsed: false,
            catalog_search: None,
            queries_search: None,
            content_rail_expanded: false,
        }
    }

    pub(crate) fn bump_object_list_epoch(&mut self, cx: &mut Context<Self>) {
        self.object_list_epoch = self.object_list_epoch.wrapping_add(1);
        browser_list::refresh_browser_list(self, cx);
    }

    pub(crate) fn set_connection_expanded(
        &mut self,
        conn_id: &ConnectionId,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        if expanded && self.conn_states.contains_key(conn_id) {
            self.maybe_load_schema_for_connection(conn_id, cx);
        }
    }

    pub(crate) fn maybe_load_schema_for_connection(
        &mut self,
        conn_id: &ConnectionId,
        cx: &mut Context<Self>,
    ) {
        let Some(ent) = self.entry(conn_id, cx) else {
            return;
        };
        let entry = ent.read(cx);
        if self
            .conn_states
            .get(conn_id)
            .is_some_and(|s| s.cache().should_skip_load())
        {
            return;
        }
        if let ConnectionState::Connected(ac) = &entry.state {
            self.load_objects_for_connection(conn_id, ac.clone(), cx);
        }
    }

    pub(crate) fn toggle_schema_expanded(
        &mut self,
        conn_id: ConnectionId,
        schema: String,
        cx: &mut Context<Self>,
    ) {
        let Some(st) = self.conn_states.get_mut(&conn_id) else {
            return;
        };
        if !st.expanded_schemas.remove(&schema) {
            st.expanded_schemas.insert(schema);
        }
        self.bump_object_list_epoch(cx);
    }

    pub(crate) fn open_new_query(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        if self.entry(conn_id, cx).is_none() {
            return;
        }
        cx.emit(TreeEvent::OpenTab(TabSpec::blank_query_editor(
            conn_id.clone(),
        )));
    }

    /// Clears cached schema objects and refetches when the connection is open.
    pub(crate) fn refresh_connection(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        let Some(ent) = self.entry(conn_id, cx) else {
            return;
        };
        let entry = ent.read(cx);
        if let Some(st) = self.conn_states.get_mut(conn_id) {
            st.cache_mut().invalidate();
        }
        if let ConnectionState::Connected(ac) = &entry.state {
            self.load_objects_for_connection(conn_id, ac.clone(), cx);
        } else {
            self.bump_object_list_epoch(cx);
        }
    }

    pub(crate) fn disconnect(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        let Some(ent) = self.entry(conn_id, cx) else {
            return;
        };
        ent.update(cx, |e, cx| {
            if let ConnectionState::Connected(ac) =
                mem::replace(&mut e.state, ConnectionState::Disconnected)
            {
                close_any_connection(ac, cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Drop the selection once its connection is gone from the registry.
    pub(crate) fn ensure_selected_connection(&mut self, cx: &App) {
        if let Some(id) = &self.selected_connection
            && self.entry(id, cx).is_none()
        {
            self.selected_connection = None;
        }
    }

    pub(crate) fn selected_connection_id(&self, cx: &App) -> Option<ConnectionId> {
        self.selected_connection_entry(cx)
            .map(|entry| entry.read(cx).id.clone())
    }

    fn ensure_search_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.catalog_search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search catalog"));
            cx.subscribe_in(&input, window, |this, input, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let q = input.read(cx).value().to_string();
                    browser_list::apply_catalog_query(this, &q, cx);
                    cx.notify();
                }
            })
            .detach();
            self.catalog_search = Some(input);
        }
        if self.queries_search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search queries"));
            cx.subscribe_in(&input, window, |_this, _input, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            self.queries_search = Some(input);
        }
    }

    pub(crate) fn toggle_pane_collapsed(&mut self, is_catalog: bool, cx: &mut Context<Self>) {
        if is_catalog {
            self.catalog_collapsed = !self.catalog_collapsed;
            if self.catalog_collapsed {
                self.catalog_search_open = false;
            }
        } else {
            self.queries_collapsed = !self.queries_collapsed;
            if self.queries_collapsed {
                self.queries_search_open = false;
            }
        }
        cx.notify();
    }

    pub(crate) fn toggle_pane_search(
        &mut self,
        is_catalog: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_catalog {
            self.catalog_collapsed = false;
            self.catalog_search_open = !self.catalog_search_open;
            if !self.catalog_search_open {
                if let Some(input) = self.catalog_search.clone() {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                browser_list::apply_catalog_query(self, "", cx);
            } else if let Some(input) = self.catalog_search.clone() {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        } else {
            self.queries_collapsed = false;
            self.queries_search_open = !self.queries_search_open;
            if !self.queries_search_open {
                if let Some(input) = self.queries_search.clone() {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
            } else if let Some(input) = self.queries_search.clone() {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn toggle_content_rail(&mut self, cx: &mut Context<Self>) {
        self.content_rail_expanded = !self.content_rail_expanded;
        cx.notify();
    }

    pub fn selected_connection_entry(&self, cx: &gpui_kit::App) -> Option<Entity<ConnectionEntry>> {
        self.selected_connection
            .as_ref()
            .and_then(|id| self.entry(id, cx))
    }

    /// Select a connection in the sidebar without opening its workspace (session restore).
    pub fn focus_connection_by_id(&mut self, conn_id: &ConnectionId, cx: &mut Context<Self>) {
        if self.entry(conn_id, cx).is_none() {
            return;
        }
        self.selected_connection = Some(conn_id.clone());
        self.selected_object = None;
        self.content_rail_expanded = true;
        self.bump_object_list_epoch(cx);
        cx.notify();
    }

    pub(crate) fn on_object_clicked(
        &mut self,
        object: DbObject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_object = Some(object.display_name());
        let Some(conn_id) = self.selected_connection.clone() else {
            return;
        };
        self.open_data_tab(object, &conn_id, cx);
        cx.notify();
    }

    pub(crate) fn open_data_tab(
        &mut self,
        object: DbObject,
        conn_id: &ConnectionId,
        cx: &mut Context<Self>,
    ) {
        self.selected_connection = Some(conn_id.clone());
        self.selected_object = Some(object.display_name());
        let Some(ent) = self.entry(conn_id, cx) else {
            return;
        };
        let ac = match &ent.read(cx).state {
            ConnectionState::Connected(ac) => Some(ac.clone()),
            _ => None,
        };
        match ac {
            Some(AnyConnection::SQLite(_)) => match object.kind {
                ObjectKind::Table | ObjectKind::View => {
                    cx.emit(TreeEvent::OpenTab(TabSpec::DataViewer {
                        conn_id: ent.read(cx).id.clone(),
                        object: object.object_ref(),
                        filter: None,
                    }));
                }
                _ => self.emit_object_info_tab(object, conn_id, cx),
            },
            Some(AnyConnection::Postgres(_)) => match object.kind {
                ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => {
                    cx.emit(TreeEvent::OpenTab(TabSpec::DataViewer {
                        conn_id: ent.read(cx).id.clone(),
                        object: object.object_ref(),
                        filter: None,
                    }));
                }
                _ => self.emit_object_info_tab(object, conn_id, cx),
            },
            Some(AnyConnection::MongoDB(_)) => {
                if matches!(object.kind, ObjectKind::Collection) {
                    cx.emit(TreeEvent::OpenTab(TabSpec::DataViewer {
                        conn_id: ent.read(cx).id.clone(),
                        object: object.object_ref(),
                        filter: None,
                    }));
                } else {
                    self.emit_object_info_tab(object, conn_id, cx);
                }
            }
            Some(AnyConnection::Redis(_)) => {
                if matches!(object.kind, ObjectKind::Key) {
                    cx.emit(TreeEvent::OpenTab(TabSpec::DataViewer {
                        conn_id: ent.read(cx).id.clone(),
                        object: object.object_ref(),
                        filter: None,
                    }));
                }
            }
            None => {}
        }
    }

    pub(crate) fn open_structure_tab(
        &mut self,
        object: DbObject,
        conn_id: &ConnectionId,
        cx: &mut Context<Self>,
    ) {
        self.selected_connection = Some(conn_id.clone());
        self.selected_object = Some(object.display_name());
        let Some(ent) = self.entry(conn_id, cx) else {
            return;
        };
        if !matches!(ent.read(cx).state, ConnectionState::Connected(_)) {
            return;
        }
        let engine = ent.read(cx).config.engine();
        let supported = match engine {
            EngineKind::Postgres => matches!(
                object.kind,
                ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
            ),
            EngineKind::SQLite => matches!(object.kind, ObjectKind::Table | ObjectKind::View),
            EngineKind::MongoDB | EngineKind::Redis => false,
        };
        if !supported {
            notify::push_info(cx, "Structure view is not available for this object yet.");
            return;
        }
        let conn_id = ent.read(cx).id.clone();
        self.open_inspector_tab(object, conn_id, cx);
    }

    fn emit_object_info_tab(
        &mut self,
        object: DbObject,
        conn_id: &ConnectionId,
        cx: &mut Context<Self>,
    ) {
        cx.emit(TreeEvent::OpenTab(TabSpec::ObjectInfo {
            conn_id: conn_id.clone(),
            object: object.object_ref(),
            kind: object.kind,
        }));
    }

    pub(crate) fn open_inspector_tab(
        &mut self,
        object: DbObject,
        conn_id: ConnectionId,
        cx: &mut Context<Self>,
    ) {
        cx.emit(TreeEvent::OpenTab(TabSpec::Inspector {
            conn_id,
            object: object.object_ref(),
        }));
    }
}

impl Render for ConnectionTree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(conn_id) = self.pending_open_connection.take() {
            let ac = self
                .entry(&conn_id, cx)
                .and_then(|ent| match &ent.read(cx).state {
                    ConnectionState::Connected(ac) => Some(ac.clone()),
                    _ => None,
                });
            if let Some(ac) = ac {
                self.open_connected_workspace(&conn_id, &ac, cx);
            }
        }

        self.ensure_selected_connection(cx);
        if let Some(conn_id) = self.selected_connection.clone() {
            self.maybe_load_schema_for_connection(&conn_id, cx);
        }
        self.ensure_search_inputs(window, cx);

        let tree_entity = cx.entity().downgrade();
        let rail = icon_rail::render_icon_rail(
            tree_entity.clone(),
            self.selected_connection.clone(),
            self.content_rail_expanded,
            connection_list::build_rail_items(self, cx),
            cx,
        );
        let browser_list = browser_list::ensure_browser_list(self, window, cx);
        browser_list::refresh_browser_list(self, cx);

        h_flex()
            .size_full()
            .min_h_0()
            .items_start()
            .child(rail)
            .when(self.content_rail_expanded, |row| {
                row.child(content_rail::render_content_rail(
                    self,
                    tree_entity,
                    browser_list,
                    cx,
                ))
            })
    }
}

impl EventEmitter<TreeEvent> for ConnectionTree {}

impl ConnectionTree {
    /// Connected connections' cached schema objects matching `query` (palette search).
    pub fn schema_palette_matches(
        &self,
        query: &str,
        cx: &gpui_kit::App,
    ) -> Vec<(ConnectionId, DbObject, EngineKind)> {
        let q = query.to_lowercase();
        let mut out = Vec::new();
        for (conn_id, state) in &self.conn_states {
            let Some(entry) = self.registry.read(cx).get(conn_id, cx) else {
                continue;
            };
            let entry = entry.read(cx);
            if !matches!(entry.state, ConnectionState::Connected(_)) {
                continue;
            }
            let engine = entry.config.engine();
            let Some(objects) = state.cache().objects() else {
                continue;
            };
            for obj in objects {
                let name = obj.display_name();
                let bare = obj.name.to_lowercase();
                let schema = obj.schema.as_ref().map(|s| s.to_lowercase());
                if q.is_empty()
                    || name.to_lowercase().contains(&q)
                    || bare.contains(&q)
                    || schema.is_some_and(|s| s.contains(&q))
                    || conn_id.to_string().to_lowercase().contains(&q)
                {
                    out.push((conn_id.clone(), obj.clone(), engine));
                }
            }
        }
        out
    }
}
