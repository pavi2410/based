//! Editor labels naming the column each `INSERT` value goes to.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use based_core::EngineKind;
use gpui_kit::component::input::{InlayHintProvider, Rope, RopeExt as _};
use gpui_kit::{App, AppContext as _, Task, Window};
use lsp_types::{InlayHint, InlayHintKind, InlayHintLabel};

use super::SchemaCache;
use crate::app::prefs;

pub struct InsertHintProvider {
    cache: Arc<SchemaCache>,
}

impl InsertHintProvider {
    pub fn new(cache: Arc<SchemaCache>) -> Rc<Self> {
        Rc::new(Self { cache })
    }
}

impl InlayHintProvider for InsertHintProvider {
    fn inlay_hints(
        &self,
        text: &Rope,
        _: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<InlayHint>>> {
        if !prefs::insert_hints(cx) {
            return Task::ready(Ok(Vec::new()));
        }
        let cache = self.cache.clone();
        let text = text.clone();
        cx.background_spawn(async move {
            let engine = cache.engine.unwrap_or(EngineKind::Postgres);
            let table_columns = |table: &str| {
                let relation = cache.find_only(table)?;
                Some(relation.columns.iter().map(|c| c.name.clone()).collect())
            };
            let hints = based_query::insert_hints(&text.to_string(), engine, table_columns);
            Ok(hints
                .into_iter()
                .map(|hint| InlayHint {
                    position: text.offset_to_position(hint.offset),
                    label: InlayHintLabel::String(format!("{}:", hint.column)),
                    kind: Some(InlayHintKind::PARAMETER),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: Some(true),
                    data: None,
                })
                .collect())
        })
    }
}
