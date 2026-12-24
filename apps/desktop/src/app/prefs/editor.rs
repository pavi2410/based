//! Query editor preferences.

use super::*;

pub fn insert_hints(cx: &App) -> bool {
    cx.global::<NativePreferences>().insert_hints
}

/// Open SQL editors observe the preferences and redraw their hints.
pub fn set_insert_hints(on: bool, cx: &mut App) {
    if insert_hints(cx) == on {
        return;
    }
    cx.update_global(|p: &mut NativePreferences, _| {
        p.insert_hints = on;
        p.save_best_effort();
    });
}
