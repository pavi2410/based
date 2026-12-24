//! SQL/JSON editors via gpui-kit `InputState::code_editor` (tree-sitter highlighting).

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme,
    input::{CompletionProvider, Editor, EditorState},
    native_menu::NativeMenu,
};
use gpui_kit::{App, Entity, IntoElement, ParentElement, Window, div, prelude::*, px};

use crate::app::prefs;
use crate::editor::SchemaCache;
use crate::editor::insert_hints::InsertHintProvider;
use crate::editor::sql_completion::{InlineAi, SqlCompletionProvider};

pub fn new_code_input(
    language: &'static str,
    initial: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let input = cx.new(|cx| {
        EditorState::new(window, cx)
            .language(language)
            .line_number(true)
            .searchable(true)
    });
    input.update(cx, |state, cx| {
        state.set_value(initial, window, cx);
    });
    input
}

pub fn new_sql_input(initial: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    new_code_input("sql", initial, window, cx)
}

/// Attach schema-aware completions and `INSERT` column labels to an existing SQL input.
pub fn attach_sql_schema(
    input: &Entity<EditorState>,
    schema_cache: Arc<SchemaCache>,
    ai: Option<InlineAi>,
    cx: &mut App,
) {
    let provider: Rc<dyn CompletionProvider> = SqlCompletionProvider::new(schema_cache.clone(), ai);
    input.update(cx, |state, cx| {
        let lsp = state.lsp_mut();
        lsp.completion_provider = Some(provider);
        lsp.inlay_hint_provider = Some(InsertHintProvider::new(schema_cache));
        // The text did not change, so ask for the hints again.
        state.refresh(cx);
    });
}

pub fn new_json_input(initial: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    new_code_input("json", initial, window, cx)
}

pub fn text_from_input(input: &Entity<EditorState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

pub fn set_input_text(input: &Entity<EditorState>, text: &str, window: &mut Window, cx: &mut App) {
    input.update(cx, |state, cx| {
        state.set_value(text, window, cx);
    });
}

/// Replace the whole text as one undoable edit (Format, AI Apply, history inserts).
///
/// Unlike [`set_input_text`], ⌘Z brings the previous text back. Use
/// `set_input_text` only to load text the user did not just ask to change.
pub fn replace_input_text(
    input: &Entity<EditorState>,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) {
    input.update(cx, |state, cx| {
        state.replace_all(text.to_string(), window, cx);
    });
}

/// Builds an editor's right-click menu from an empty one.
pub type EditorMenu = Rc<dyn Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu>;

fn code_editor_shell(
    input: &Entity<EditorState>,
    is_error: bool,
    readonly: bool,
    cx: &App,
    height: Option<f32>,
    menu: Option<EditorMenu>,
) -> impl IntoElement {
    let font = prefs::code_font_family(cx);
    let weight = prefs::code_font_weight(cx);
    let size = px(prefs::editor_size_token(cx).editor_px());

    let mut shell = div().font_family(font).font_weight(weight).text_size(size);

    if let Some(height) = height {
        shell = shell.h(px(height));
    } else {
        shell = shell.flex_1().min_h_0().h_full();
    }

    shell.child(
        Editor::new(input)
            .h_full()
            .readonly(readonly)
            .when(is_error, |this| this.border_color(cx.theme().danger))
            .when_some(menu, |this, menu| {
                this.context_menu(move |m, window, cx| menu(m, window, cx))
            }),
    )
}

/// Full-height code editor surface for query / pipeline panels.
pub fn code_editor_area(
    input: &Entity<EditorState>,
    is_error: bool,
    height: f32,
    cx: &App,
) -> impl IntoElement {
    code_editor_shell(input, is_error, false, cx, Some(height), None)
}

/// Flex child that fills remaining panel height (schema DDL, query editors).
pub fn code_editor_flex(
    input: &Entity<EditorState>,
    is_error: bool,
    readonly: bool,
    cx: &App,
) -> impl IntoElement {
    code_editor_shell(input, is_error, readonly, cx, None, None)
}

/// [`code_editor_flex`] with its own right-click menu.
pub fn code_editor_flex_with_menu(
    input: &Entity<EditorState>,
    is_error: bool,
    menu: EditorMenu,
    cx: &App,
) -> impl IntoElement {
    code_editor_shell(input, is_error, false, cx, None, Some(menu))
}
