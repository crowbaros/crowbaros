// SPDX-License-Identifier: MIT

use super::Stage;
use crowbar_theme::review::Syntax;
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use Syntax::{Comment, Keyword, Literal, Number, Plain, Punctuation};

type Line = &'static [(Syntax, &'static str)];

const ACTIVE: usize = 6;
const CODE: [Line; 29] = [
    &[(Comment, "/// Waits for the tide to turn.")],
    &[
        (Keyword, "pub fn "),
        (Plain, "next_slack"),
        (Punctuation, "("),
        (Plain, "tides"),
        (Punctuation, ": &["),
        (Keyword, "Tide"),
        (Punctuation, "], "),
        (Plain, "now"),
        (Punctuation, ": "),
        (Keyword, "Time"),
        (Punctuation, ") {"),
    ],
    &[
        (Keyword, "    let "),
        (Plain, "limit "),
        (Punctuation, "= "),
        (Number, "0.25"),
        (Punctuation, ";"),
    ],
    &[
        (Keyword, "    for "),
        (Plain, "tide "),
        (Keyword, "in "),
        (Plain, "tides"),
        (Punctuation, ".iter()."),
        (Plain, "skip"),
        (Punctuation, "("),
        (Number, "1"),
        (Punctuation, ") {"),
    ],
    &[
        (Keyword, "        if "),
        (Plain, "tide"),
        (Punctuation, "."),
        (Plain, "at "),
        (Punctuation, "> "),
        (Plain, "now "),
        (Punctuation, "&& "),
        (Plain, "tide"),
        (Punctuation, "."),
        (Plain, "speed "),
        (Punctuation, "< "),
        (Plain, "limit "),
        (Punctuation, "{"),
    ],
    &[
        (Plain, "            log"),
        (Punctuation, "("),
        (Literal, "\"slack water at {}\""),
        (Punctuation, ", "),
        (Plain, "tide"),
        (Punctuation, "."),
        (Plain, "at"),
        (Punctuation, ");"),
    ],
    &[
        (Keyword, "            return Some"),
        (Punctuation, "("),
        (Plain, "tide"),
        (Punctuation, "."),
        (Plain, "at"),
        (Punctuation, ");"),
    ],
    &[(Punctuation, "        }")],
    &[(Punctuation, "    }")],
    &[(Comment, "    // Nothing turns before the end of the table.")],
    &[(Keyword, "    None")],
    &[(Punctuation, "}")],
    &[],
    &[
        (Keyword, "const "),
        (Plain, "HARBORS"),
        (Punctuation, ": ["),
        (Keyword, "&str"),
        (Punctuation, "; "),
        (Number, "3"),
        (Punctuation, "] = ["),
    ],
    &[
        (Literal, "    \"Alder\""),
        (Punctuation, ", "),
        (Literal, "\"Bracken\""),
        (Punctuation, ", "),
        (Literal, "\"Cove\""),
        (Punctuation, ","),
    ],
    &[(Punctuation, "];")],
    &[],
    &[(Comment, "/// How far the water falls, in meters.")],
    &[
        (Keyword, "pub fn "),
        (Plain, "range"),
        (Punctuation, "("),
        (Plain, "tides"),
        (Punctuation, ": &["),
        (Keyword, "Tide"),
        (Punctuation, "]) -> "),
        (Keyword, "f64 "),
        (Punctuation, "{"),
    ],
    &[
        (Keyword, "    let "),
        (Plain, "high "),
        (Punctuation, "= "),
        (Plain, "tides"),
        (Punctuation, ".iter().map(|"),
        (Plain, "tide"),
        (Punctuation, "| "),
        (Plain, "tide"),
        (Punctuation, "."),
        (Plain, "level"),
        (Punctuation, ");"),
    ],
    &[
        (Keyword, "    let "),
        (Plain, "low "),
        (Punctuation, "= "),
        (Plain, "high"),
        (Punctuation, ".clone();"),
    ],
    &[
        (Plain, "    high"),
        (Punctuation, "."),
        (Plain, "fold"),
        (Punctuation, "("),
        (Number, "0.0"),
        (Punctuation, ", "),
        (Keyword, "f64"),
        (Punctuation, "::"),
        (Plain, "max"),
        (Punctuation, ") - "),
        (Plain, "low"),
        (Punctuation, "."),
        (Plain, "fold"),
        (Punctuation, "("),
        (Number, "99.0"),
        (Punctuation, ", "),
        (Keyword, "f64"),
        (Punctuation, "::"),
        (Plain, "min"),
        (Punctuation, ")"),
    ],
    &[(Punctuation, "}")],
    &[],
    &[(Punctuation, "#["), (Keyword, "test"), (Punctuation, "]")],
    &[
        (Keyword, "fn "),
        (Plain, "a_flat_sea_has_no_range"),
        (Punctuation, "() {"),
    ],
    &[
        (Plain, "    assert_eq!"),
        (Punctuation, "("),
        (Plain, "range"),
        (Punctuation, "(&["),
        (Keyword, "Tide"),
        (Punctuation, "::"),
        (Plain, "at"),
        (Punctuation, "("),
        (Literal, "\"09:41\""),
        (Punctuation, ", "),
        (Number, "1.8"),
        (Punctuation, ")]), "),
        (Number, "0.0"),
        (Punctuation, ");"),
    ],
    &[(Punctuation, "}")],
    &[],
];

fn styled(parts: impl IntoIterator<Item = (u32, String)>) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for (ink, part) in parts {
        let start = text.len();
        text.push_str(&part);
        highlights.push((
            start..text.len(),
            HighlightStyle {
                color: Some(rgb(ink).into()),
                ..Default::default()
            },
        ));
    }
    StyledText::new(text).with_highlights(highlights)
}

fn whole_lines() -> Div {
    div()
        .size_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .flex_wrap()
        .content_start()
}

fn editor(stage: &Stage, k: f32) -> Div {
    let p = stage.p;
    let ink = |syntax| match syntax {
        Plain => p.text,
        Keyword => p.inks.keyword,
        Comment => p.inks.comment,
        Literal => p.inks.string,
        Number => p.inks.number,
        Punctuation => p.inks.punctuation,
    };
    let height = p.mono.line(20.) * k;
    let lines = CODE.iter().enumerate().map(|(index, line)| {
        let active = index == ACTIVE;
        div()
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .h(height)
            .when(active, |d| d.bg(rgb(p.surface)))
            .child(
                div()
                    .w(px(40. * k))
                    .flex_none()
                    .pr(px(12. * k))
                    .text_right()
                    .text_color(rgb(if active { p.focus } else { p.muted }))
                    .child((index + 18).to_string()),
            )
            .child(div().whitespace_nowrap().child(styled(
                line.iter().map(|&(syntax, text)| (ink(syntax), text.to_owned())),
            )))
            .when(active, |d| d.child(div().w(px(2.)).h(height * 0.8).bg(rgb(p.focus))))
    });
    stage
        .frame(true, p.canvas)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(stage.titlebar(Icon::Pencil, "tides.rs — Editor", true, k))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .py(px(8. * k))
                .font(p.mono.font())
                .text_size(p.mono.px(13.) * k)
                .child(whole_lines().children(lines)),
        )
}

fn terminal(stage: &Stage, k: f32) -> Div {
    let p = stage.p;
    let [_, red, green, yellow, blue, magenta, cyan, ..] = stage.ansi;
    let height = p.mono.line(20.) * k;
    let line = |parts: &[(u32, &str)]| {
        div()
            .w_full()
            .flex_none()
            .h(height)
            .whitespace_nowrap()
            .child(styled(parts.iter().map(|&(ink, text)| (ink, text.to_owned()))))
    };
    let prompt = |command: &'static str| {
        line(&[
            (green, "alder"),
            (p.muted, ":"),
            (blue, "~/tides"),
            (p.text, "$ "),
            (p.text, command),
        ])
    };
    let slots = stage.ansi.iter().enumerate().map(|(index, &color)| {
        div()
            .w(relative(0.125))
            .flex()
            .items_center()
            .gap(px(4. * k))
            .h(height)
            .child(div().size(px(10. * k)).rounded(px(2.)).bg(rgb(color)))
            .child(div().text_color(rgb(color)).child(format!("{index:>2}")))
    });
    stage
        .frame(false, p.canvas)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(stage.titlebar(Icon::Terminal, "Terminal", false, k))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(10. * k))
                .font(p.mono.font())
                .text_size(p.mono.px(13.) * k)
                .child(
                    whole_lines()
                        .child(prompt("colors"))
                        .child(
                            div()
                                .w_full()
                                .flex_none()
                                .pb(px(6. * k))
                                .flex()
                                .flex_wrap()
                                .children(slots),
                        )
                        .child(
                            div().w_full().flex_none().h(height).flex().child(
                                div()
                                    .bg(rgb(p.line))
                                    .text_color(rgb(stage.selected_text))
                                    .child("selected text in the terminal"),
                            ),
                        )
                        .child(prompt("git status --short"))
                        .child(line(&[(green, "A  "), (p.text, "charts/cove.csv")]))
                        .child(line(&[(red, " M "), (p.text, "src/tides.rs")]))
                        .child(prompt("cargo test"))
                        .child(line(&[(green, "   Compiling "), (p.text, "tides v0.3.0")]))
                        .child(line(&[
                            (yellow, "warning"),
                            (p.text, ": unused variable "),
                            (cyan, "`drift`"),
                        ]))
                        .child(line(&[(p.text, "test slack_water ... "), (green, "ok")]))
                        .child(line(&[(p.text, "test spring_tide ... "), (red, "FAILED")]))
                        .child(line(&[(magenta, "note"), (p.text, ": 1 passed, 1 failed in 0.42 s")]))
                        .child(prompt("cargo run -- slack --week 20"))
                        .child(line(&[(blue, "Mon"), (p.text, "  06:12   0.21 kn   Alder")]))
                        .child(line(&[(blue, "Tue"), (p.text, "  07:03   0.18 kn   Alder")]))
                        .child(line(&[(blue, "Wed"), (p.text, "  08:20   0.24 kn   Bracken")]))
                        .child(line(&[(blue, "Thu"), (p.text, "  09:41   0.09 kn   Cove")]))
                        .child(line(&[(green, "Thursday at 09:41 is the calmest.")]))
                        .child(prompt("").child(div())),
                ),
        )
}

pub(super) fn view(stage: &Stage, width: f32) -> Div {
    let k = (width / 560.).clamp(0.72, 1.1).max(width / 1040.).min(1.3);
    div()
        .size_full()
        .rounded(px(9.))
        .p(px(if width < 420. { 8. } else { 16. }))
        .flex()
        .gap(px(if width < 420. { 8. } else { 16. }))
        .when(width < 860., Styled::flex_col)
        .bg(rgb(stage.p.surface_elevated))
        .text_color(rgb(stage.p.text))
        .child(editor(stage, k))
        .child(terminal(stage, k))
}
