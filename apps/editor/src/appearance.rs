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
    let keyword = Some(token(p.inks.keyword));
    let literal = Some(token(p.inks.string));
    let number = Some(token(p.inks.number));
    let punctuation = Some(token(p.inks.punctuation));
    let comment = Some(token(p.inks.comment));
    let mut syntax = SyntaxColors::default();
    syntax.keyword = keyword;
    syntax.function = keyword;
    syntax.property = keyword;
    syntax.title = keyword;
    syntax.type_ = keyword;
    syntax.string = literal;
    syntax.text_literal = literal;
    syntax.number = number;
    syntax.boolean = number;
    syntax.constant = number;
    syntax.comment = comment;
    syntax.comment_doc = comment;
    syntax.punctuation = punctuation;
    syntax.operator = punctuation;
    style.syntax = syntax;
    style.editor_background = Some(rgb(p.canvas).into());
    style.editor_foreground = Some(rgb(p.text).into());
    style.editor_line_number = Some(rgb(p.muted).into());
    style.editor_active_line = Some(rgb(p.surface).into());
    style.editor_active_line_number = Some(rgb(p.focus).into());
}
