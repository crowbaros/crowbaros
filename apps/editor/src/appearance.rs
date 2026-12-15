// SPDX-License-Identifier: MIT
use crowbar_ui::{UiPalette, sync_component_theme};
use gpui::{App, rgb};
use gpui_component::Theme;
use gpui_component::highlighter::{SyntaxColors, ThemeStyle};
use std::sync::Arc;

fn token(color: u32) -> ThemeStyle {
    #[expect(
        clippy::expect_used,
        reason = "literal six-digit RGB hex color is always a valid ThemeStyle"
    )]
    serde_json::from_value(serde_json::json!({"color":format!("#{color:06x}")}))
        .expect("a six-digit RGB color is a valid theme style")
}

pub(crate) fn apply(p: UiPalette, cx: &mut App) {
    sync_component_theme(p, cx);
    let theme = Theme::global_mut(cx);
    theme.mono_font_size = p.mono.px(14.);
    let style = &mut Arc::make_mut(&mut theme.highlight_theme).style;
    let accent = Some(token(p.focus));
    let literal = Some(token(p.success));
    let muted = Some(token(p.muted));
    let mut syntax = SyntaxColors::default();
    syntax.keyword = accent;
    syntax.function = accent;
    syntax.property = accent;
    syntax.title = accent;
    syntax.type_ = accent;
    syntax.string = literal;
    syntax.text_literal = literal;
    syntax.number = Some(token(p.warning));
    syntax.boolean = Some(token(p.warning));
    syntax.comment = muted;
    syntax.comment_doc = muted;
    syntax.punctuation = muted;
    style.syntax = syntax;
    style.editor_background = Some(rgb(p.canvas).into());
    style.editor_foreground = Some(rgb(p.text).into());
    style.editor_line_number = Some(rgb(p.muted).into());
    style.editor_active_line = Some(rgb(p.surface).into());
    style.editor_active_line_number = Some(rgb(p.focus).into());
}
