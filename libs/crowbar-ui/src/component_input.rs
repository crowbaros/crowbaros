//! A single-line text field from the component library, drawn as our apps
//! drew it before the library's 0.12: 12px to each side, the window's own
//! background, a faint shadow where the theme has shadows, and the focus
//! colour on its border while it has focus, with no ring outside it.

use crate::spelling::WordAt;
use gpui::{App, Entity, Focusable, Styled, Window, prelude::FluentBuilder};
use gpui_component::{
    ActiveTheme, Rope, RopeExt,
    input::{Input, InputState},
};
use std::ops::Range;

/// The field for `state`, as every app of ours draws one.
pub fn component_input(state: &Entity<InputState>, window: &Window, cx: &App) -> Input {
    let theme = cx.theme();
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    Input::new(state)
        .focus_bordered(false)
        .px(gpui::px(12.))
        .bg(theme.background)
        .when(theme.shadow, Styled::shadow_xs)
        .when(focused, |input| input.border_color(theme.ring))
}

/// The character a press landed on, when `offset` is the nearest caret and `over` says whether the press is on the
/// glyphs of a range. A press on blank space is on none.
pub fn pressed_character(text: &Rope, offset: usize, over: impl Fn(&Range<usize>) -> bool) -> Option<WordAt> {
    let previous = text.floor_char_boundary(offset.saturating_sub(1));
    [offset, previous].into_iter().find_map(|start| {
        let end = start + text.char_at(start)?.len_utf8();
        over(&(start..end)).then_some(WordAt::Character(start))
    })
}

/// Whether a press for a context menu landed in `selection`, which then stays as it is.
pub fn press_keeps(selection: &Range<usize>, offset: usize, at: Option<WordAt>) -> bool {
    !selection.is_empty() && at.map_or_else(|| selection.contains(&offset), |at| at.matches(selection))
}
