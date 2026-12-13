// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeColors, builtin_theme, contrast_ratio, mix,
    review::{self, Status, Syntax},
};

fn check_ink(name: &str, c: &ThemeColors, gaps: &mut Vec<String>) {
    let mut check = |(role, ink): (&str, u32), ground| {
        let ratio = contrast_ratio(ink, ground);
        if ratio < 4.5 {
            gaps.push(format!("{name} {role} on #{ground:06x} at {ratio:.3}"));
        }
    };
    for surface in [c.canvas, c.surface, c.surface_elevated] {
        let selected = review::selection(c, surface);
        for syntax in [
            Syntax::Plain,
            Syntax::Keyword,
            Syntax::Literal,
            Syntax::Number,
            Syntax::Comment,
            Syntax::Punctuation,
        ] {
            check(syntax.ink(c), selected);
        }
        for status in [Status::Danger, Status::Warning, Status::Success] {
            check(status.ink(c), selected);
        }
    }
    let dark = contrast_ratio(0xffffff, c.canvas) >= contrast_ratio(0, c.canvas);
    let hover = if dark { 0.10_f32 } else { 0.07_f32 };
    check(Status::Danger.ink(c), mix(c.canvas, c.danger, f64::from(0.14_f32)));
    check(Status::Danger.ink(c), mix(c.surface_elevated, c.text, f64::from(hover)));
}

#[test]
fn nullkeel_and_studio_keep_selection_and_destructive_actions_readable() {
    let mut gaps = Vec::new();
    for id in [
        "nullkeel-dark",
        "nullkeel-light",
        "nullkeel-black",
        "nullkeel-paper",
        "nullkeel-mono",
        "warm-paper",
    ] {
        let theme = builtin_theme(id).unwrap();
        check_ink(id, &theme.colors, &mut gaps);
    }
    check_ink("Studio Mode", &ThemeColors::studio_neutral(), &mut gaps);
    assert!(gaps.is_empty(), "{}", gaps.join("\n"));
}
