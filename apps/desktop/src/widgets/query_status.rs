//! Query status widgets — toolbar indicator and error card for SQL query panels.

use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    live_region::LiveRegion,
    spinner::Spinner,
};
use gpui_kit::{prelude::*, *};

use time::OffsetDateTime;

use crate::widgets::datetime::format_relative;

/// Engine-agnostic representation of a query execution state.
///
/// Each engine converts its own `QueryStatus` enum into this type before
/// calling [`query_status_indicator`] or [`query_error_card`].
#[derive(Clone)]
pub enum QueryStatusDisplay {
    Idle,
    Running,
    /// Stopped by the user after this long.
    Cancelled {
        after_ms: u64,
    },
    Done {
        rows: usize,
        /// Present for engines that report affected-row counts (e.g. Postgres DML).
        affected: Option<u64>,
        elapsed_ms: u64,
        /// When the result finished loading.
        finished_at: OffsetDateTime,
    },
    Error(SharedString),
}

/// Right-aligned status cluster shown at the end of a query-editor toolbar.
pub fn query_status_indicator(status: &QueryStatusDisplay, cx: &mut App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    match status {
        QueryStatusDisplay::Idle => h_flex()
            .gap(px(6.0))
            .items_center()
            .child(
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(muted.opacity(0.55)),
            )
            .child(div().text_xs().text_color(muted).child("Ready"))
            .into_any_element(),
        QueryStatusDisplay::Cancelled { .. } => h_flex()
            .gap(px(6.0))
            .items_center()
            .child(div().text_xs().text_color(muted).child("Stopped"))
            .into_any_element(),
        QueryStatusDisplay::Running => h_flex()
            .gap(px(6.0))
            .items_center()
            .child(Spinner::new().xsmall().color(cx.theme().primary))
            .child(div().text_xs().text_color(muted).child("Running"))
            .into_any_element(),
        QueryStatusDisplay::Done { .. } => {
            let success = cx.theme().success_foreground;
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(
                    Icon::new(IconName::CircleCheck)
                        .text_color(success)
                        .xsmall(),
                )
                .into_any_element()
        }
        QueryStatusDisplay::Error(_) => {
            let danger = cx.theme().danger_foreground;
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .text_color(danger)
                        .xsmall(),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(danger)
                        .child("Failed"),
                )
                .into_any_element()
        }
    }
}

/// Stats for the result header: state dot, rows or affected count, time, and age.
pub fn query_result_meta(
    status: &QueryStatusDisplay,
    running_ms: Option<u64>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, fg) = (theme.muted_foreground, theme.foreground);
    let dot = |color: Hsla| div().size(px(7.0)).rounded_full().bg(color);
    let row = h_flex()
        .gap(px(8.0))
        .items_center()
        .text_xs()
        .text_color(muted);
    match status {
        QueryStatusDisplay::Idle => row
            .child(dot(muted.opacity(0.55)))
            .child("Ready")
            .into_any_element(),
        QueryStatusDisplay::Running => row
            .child(Spinner::new().xsmall().color(theme.primary))
            .child("Running")
            .children(running_ms.map(|ms| {
                div()
                    .text_color(fg)
                    .child(format!("{:.1} s", ms as f32 / 1000.0))
            }))
            .into_any_element(),
        QueryStatusDisplay::Cancelled { after_ms } => row
            .child(dot(theme.warning))
            .child(format!("Stopped after {:.1} s", *after_ms as f32 / 1000.0))
            .into_any_element(),
        QueryStatusDisplay::Error(_) => row
            .child(dot(theme.danger))
            .child(div().text_color(theme.danger).child("Failed"))
            .into_any_element(),
        QueryStatusDisplay::Done {
            rows,
            affected,
            elapsed_ms,
            finished_at,
        } => {
            let count = match affected {
                Some(n) if *rows == 0 => format!("{n} rows affected"),
                _ => format!("{rows} rows"),
            };
            row.child(dot(theme.success_foreground))
                .child(div().text_color(fg).child(count))
                .child(format!("{elapsed_ms} ms"))
                .child(format_relative(*finished_at, OffsetDateTime::now_utc()))
                .into_any_element()
        }
    }
}

/// What a screen reader says when the status changes; empty says nothing. Elapsed
/// time keeps a repeat run with the same result from being silent.
pub fn query_status_announcement(status: &QueryStatusDisplay) -> SharedString {
    let rows = |n: u64| {
        if n == 1 {
            "1 row".to_string()
        } else {
            format!("{n} rows")
        }
    };
    match status {
        QueryStatusDisplay::Idle => SharedString::default(),
        QueryStatusDisplay::Running => "Running query".into(),
        QueryStatusDisplay::Cancelled { .. } => "Query stopped".into(),
        QueryStatusDisplay::Done {
            rows: n,
            affected,
            elapsed_ms,
            ..
        } => {
            let what = match affected {
                Some(a) if *n == 0 => format!("{} affected", rows(*a)),
                _ => rows(*n as u64),
            };
            format!("Query finished: {what} in {elapsed_ms} ms").into()
        }
        QueryStatusDisplay::Error(message) => format!("Query failed: {message}").into(),
    }
}

/// Invisible region that announces status changes to screen readers, so a run's
/// outcome is heard without moving focus from the editor.
pub fn query_status_live_region(
    id: impl Into<ElementId>,
    status: &QueryStatusDisplay,
) -> LiveRegion {
    LiveRegion::new(id, query_status_announcement(status))
        .absolute()
        .size_0()
        .overflow_hidden()
}

/// Trailing text for query-editor breadcrumbs: rows, affected, elapsed time, and age.
pub fn tab_breadcrumb_query_trailing(
    status: &QueryStatusDisplay,
    cx: &mut App,
) -> Option<AnyElement> {
    let QueryStatusDisplay::Done {
        rows,
        affected,
        elapsed_ms,
        finished_at,
    } = status
    else {
        return None;
    };
    let muted = cx.theme().muted_foreground;
    let mut parts = vec![format!("{rows} rows")];
    if let Some(n) = affected {
        parts.push(format!("{n} affected"));
    }
    parts.push(format!("{elapsed_ms} ms"));
    parts.push(format_relative(*finished_at, OffsetDateTime::now_utc()));
    Some(
        div()
            .flex_shrink_0()
            .text_xs()
            .text_color(muted)
            .child(parts.join(" · "))
            .into_any_element(),
    )
}

/// Danger-bordered mono error card with a copy button and an optional leading action.
///
/// Wrap the returned element in a `div().flex_1().min_h(px(0.0)).p_3()` to get
/// the standard padded full-height messages-pane layout.
pub fn query_error_card(
    id: impl Into<ElementId>,
    error: SharedString,
    action: Option<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let err_fg = theme.danger_foreground;
    let danger_bg = theme.danger.opacity(0.06);
    let danger_border = theme.danger.opacity(0.20);
    let mono = theme.mono_font_family.clone();
    let copy_text = error.clone();
    h_flex()
        .id(id.into())
        .p_3()
        .gap_2()
        .items_start()
        .rounded(px(6.0))
        .border_1()
        .border_color(danger_border)
        .bg(danger_bg)
        .child(
            div().mt(px(2.0)).child(
                Icon::new(IconName::TriangleAlert)
                    .text_color(err_fg)
                    .xsmall(),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_family(mono)
                .text_color(err_fg)
                .child(error),
        )
        .children(action)
        .child(
            Button::new("error-copy")
                .ghost()
                .xsmall()
                .icon(IconName::Copy)
                .tooltip(SharedString::from("Copy error"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_text.to_string()));
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::{QueryStatusDisplay, query_status_announcement};
    use time::OffsetDateTime;

    #[test]
    fn announcements_name_the_outcome() {
        let done = |rows, affected| QueryStatusDisplay::Done {
            rows,
            affected,
            elapsed_ms: 12,
            finished_at: OffsetDateTime::UNIX_EPOCH,
        };
        let say = |s: &QueryStatusDisplay| query_status_announcement(s).to_string();
        assert_eq!(say(&QueryStatusDisplay::Idle), "");
        assert_eq!(say(&done(1, None)), "Query finished: 1 row in 12 ms");
        assert_eq!(
            say(&done(0, Some(3))),
            "Query finished: 3 rows affected in 12 ms"
        );
        assert_eq!(
            say(&QueryStatusDisplay::Error("no such table: x".into())),
            "Query failed: no such table: x"
        );
    }
}
