// SPDX-License-Identifier: MIT

use std::ops::Range;

use crowbar_spelling::{Checker, IgnoredWords, Unavailable};
use crowbar_theme::{accessibility::ContrastMode, builtin, contrast_ratio};
use crowbar_ui::spelling::install_for_tests;
use gpui::{
    AppContext, Context, Entity, EntityInputHandler, FocusHandle, Focusable, Font, FontStyle, FontWeight, Hsla,
    TestAppContext, VisualTestContext, Window, div, prelude::*, px, rgb, size,
};

use super::{
    Composer, ComposerEvent, ComposerText, bind,
    markdown_edit::{
        ListKind, TextEdit, backspace_pair_edit, backtick_edit, list_indent_edit, parse_list_line, shift_enter_edit,
    },
    markdown_style::{
        build_styled_composer, effective_tinted_rgb, fenced_block_alpha, inline_code_alpha, syntax_muted_rgb,
    },
};
use crate::theme::{Palette, Preferences, Theme};

fn apply(text: &str, edit: &TextEdit) -> (String, Range<usize>) {
    let mut out = String::with_capacity(text.len() - edit.range.len() + edit.replacement.len());
    out.push_str(&text[..edit.range.start]);
    out.push_str(&edit.replacement);
    out.push_str(&text[edit.range.end..]);
    (out, edit.selection_after.clone())
}

fn cursor_at(text: &str, needle: &str) -> Range<usize> {
    let pos = text.find(needle).expect("needle not found") + needle.len();
    pos..pos
}

#[test]
fn shift_enter_continues_ordered_bullet_and_task_lists() {
    for (input, expected) in [
        ("1. first", "1. first\n2. "),
        ("1) first", "1) first\n2) "),
        ("9. nine", "9. nine\n10. "),
        ("- alpha", "- alpha\n- "),
        ("* alpha", "* alpha\n* "),
        ("+ alpha", "+ alpha\n+ "),
        ("  - indented", "  - indented\n  - "),
        ("- [ ] todo", "- [ ] todo\n- [ ] "),
        ("- [x] done", "- [x] done\n- [ ] "),
        ("* [X] done", "* [X] done\n* [ ] "),
        ("1. [ ] step one", "1. [ ] step one\n2. [ ] "),
        ("1) [x] step one", "1) [x] step one\n2) [ ] "),
    ] {
        let len = input.len();
        let edit = shift_enter_edit(input, len..len).expect(input);
        let (out, sel) = apply(input, &edit);
        assert_eq!(out, expected, "input={input:?}");
        assert_eq!(sel, out.len()..out.len(), "input={input:?}");
    }
}

#[test]
fn shift_enter_ignores_thematic_breaks_and_caret_inside_marker_and_splits_mid_line() {
    for hr in ["---", "***", "___", "* * *", "- - -", "  - - -  "] {
        assert_eq!(shift_enter_edit(hr, hr.len()..hr.len()), None, "hr={hr:?}");
        assert_eq!(parse_list_line(hr), None, "hr={hr:?}");
    }

    let input = "1. hello world";
    let split_at = "1. hello".len();
    let edit = shift_enter_edit(input, split_at..split_at).unwrap();
    let (out, sel) = apply(input, &edit);
    assert_eq!(out, "1. hello\n2.  world");
    assert_eq!(sel, "1. hello\n2. ".len().."1. hello\n2. ".len());

    assert_eq!(shift_enter_edit(input, 0..0), None);
    assert_eq!(shift_enter_edit(input, 1..1), None);
    assert_eq!(shift_enter_edit(input, 2..2), None);
}

#[test]
fn shift_enter_exits_top_level_empty_item_renumbering_siblings_and_outdents_nested_empty_item() {
    for empty in ["- ", "* ", "+ ", "1. ", "1) ", "- [ ] ", "- [x] ", "1. [ ] "] {
        let edit = shift_enter_edit(empty, empty.len()..empty.len()).expect(empty);
        let (out, sel) = apply(empty, &edit);
        assert_eq!(out, "", "empty={empty:?}");
        assert_eq!(sel, 0..0);
    }

    let mid_exit = "1. alpha\n2. \n3. gamma";
    let pos = "1. alpha\n2. ".len();
    let edit = shift_enter_edit(mid_exit, pos..pos).unwrap();
    let (out, sel) = apply(mid_exit, &edit);
    assert_eq!(out, "1. alpha\n\n2. gamma");
    assert_eq!(sel, "1. alpha\n".len().."1. alpha\n".len());

    let nested = "1. parent\n   - child\n   - ";
    let edit = shift_enter_edit(nested, nested.len()..nested.len()).unwrap();
    let (out, sel) = apply(nested, &edit);
    assert_eq!(out, "1. parent\n   - child\n2. ");
    assert_eq!(sel, out.len()..out.len());

    let exit_edit = shift_enter_edit(&out, sel).unwrap();
    let (out2, sel2) = apply(&out, &exit_edit);
    assert_eq!(out2, "1. parent\n   - child\n");
    assert_eq!(sel2, out2.len()..out2.len());

    let nested_mid = "1. first\n   1. sub a\n   2. \n   3. sub b\n2. second";
    let pos = "1. first\n   1. sub a\n   2. ".len();
    let edit = shift_enter_edit(nested_mid, pos..pos).unwrap();
    let (out, sel) = apply(nested_mid, &edit);
    assert_eq!(out, "1. first\n   1. sub a\n2. \n   1. sub b\n3. second");
    assert_eq!(
        sel,
        "1. first\n   1. sub a\n2. ".len().."1. first\n   1. sub a\n2. ".len()
    );
}

#[test]
fn shift_enter_preserves_children_at_eol_and_widens_children_on_mid_line_digit_growth() {
    let eol_with_child = "8. a\n9. b\n   - child";
    let edit = shift_enter_edit(eol_with_child, cursor_at(eol_with_child, "9. b")).unwrap();
    let (out, sel) = apply(eol_with_child, &edit);
    assert_eq!(out, "8. a\n9. b\n   - child\n10. ");
    assert_eq!(sel, out.len()..out.len());

    let eol_with_continuation = "1. a\n   continuation\n2. b";
    let edit = shift_enter_edit(eol_with_continuation, cursor_at(eol_with_continuation, "1. a")).unwrap();
    let (out, sel) = apply(eol_with_continuation, &edit);
    assert_eq!(out, "1. a\n   continuation\n2. \n3. b");
    let expected_pos = "1. a\n   continuation\n2. ".len();
    assert_eq!(sel, expected_pos..expected_pos);

    let mid_split_growth = "8. a\n9. hello world\n   - child";
    let edit = shift_enter_edit(mid_split_growth, cursor_at(mid_split_growth, "9. hello")).unwrap();
    let (out, sel) = apply(mid_split_growth, &edit);
    assert_eq!(out, "8. a\n9. hello\n10.  world\n    - child");
    let expected_pos = "8. a\n9. hello\n10. ".len();
    assert_eq!(sel, expected_pos..expected_pos);
}

#[test]
fn shift_enter_renumbers_following_ordered_siblings_and_adjusts_child_indent_on_digit_growth() {
    let mid = "1. alpha\n2. beta\n3. gamma";
    let edit = shift_enter_edit(mid, cursor_at(mid, "1. alpha")).unwrap();
    let (out, sel) = apply(mid, &edit);
    assert_eq!(out, "1. alpha\n2. \n3. beta\n4. gamma");
    assert_eq!(sel, "1. alpha\n2. ".len().."1. alpha\n2. ".len());

    let mixed_delim = "1. alpha\n2) beta";
    let edit = shift_enter_edit(mixed_delim, cursor_at(mixed_delim, "1. alpha")).unwrap();
    let (out, _) = apply(mixed_delim, &edit);
    assert_eq!(out, "1. alpha\n2. \n2) beta");

    let digit_growth =
        "8. eight\n9. nine\n   - nested bullet\n     - deeper\n   ```rust\n   fn f() {}\n   ```\n10. ten";
    let edit = shift_enter_edit(digit_growth, cursor_at(digit_growth, "8. eight")).unwrap();
    let (out, sel) = apply(digit_growth, &edit);
    assert_eq!(
        out,
        "8. eight\n9. \n10. nine\n    - nested bullet\n      - deeper\n    ```rust\n    fn f() {}\n    ```\n11. ten"
    );
    assert_eq!(sel, "8. eight\n9. ".len().."8. eight\n9. ".len());
}

#[test]
fn shift_enter_skips_list_continuation_in_fenced_blocks_and_selection_and_preserves_code_indent() {
    let fenced_list = "```markdown\n1. not a live list\n```";
    assert_eq!(
        shift_enter_edit(fenced_list, cursor_at(fenced_list, "1. not a live list")),
        None
    );

    let fenced_indented = "```rust\nfn main() {\n    let x = 1;\n}";
    let edit = shift_enter_edit(fenced_indented, cursor_at(fenced_indented, "let x = 1;")).unwrap();
    let (out, sel) = apply(fenced_indented, &edit);
    assert_eq!(out, "```rust\nfn main() {\n    let x = 1;\n    \n}");
    let expected_pos = "```rust\nfn main() {\n    let x = 1;\n    ".len();
    assert_eq!(sel, expected_pos..expected_pos);

    let with_sel = "- alpha";
    assert_eq!(shift_enter_edit(with_sel, 2..7), None);
}

#[test]
fn tab_and_shift_tab_nest_outdent_and_renumber_ordered_and_bullet_lists() {
    let ordered = "1. alpha\n2. beta\n3. gamma";
    let edit = list_indent_edit(ordered, cursor_at(ordered, "2. be"), false).unwrap();
    let (out1, sel1) = apply(ordered, &edit);
    assert_eq!(out1, "1. alpha\n   1. beta\n2. gamma");
    assert_eq!(sel1, "1. alpha\n   1. be".len().."1. alpha\n   1. be".len());

    let edit2 = list_indent_edit(&out1, cursor_at(&out1, "2. gamma"), false).unwrap();
    let (out2, _) = apply(&out1, &edit2);
    assert_eq!(out2, "1. alpha\n   1. beta\n   2. gamma");

    let outdent1 = list_indent_edit(&out2, cursor_at(&out2, "1. beta"), true).unwrap();
    let (out3, _) = apply(&out2, &outdent1);
    assert_eq!(out3, "1. alpha\n2. beta\n   1. gamma");

    let shrink = "8. eight\n9. nine\n10. ten\n    - child";
    let edit = list_indent_edit(shrink, cursor_at(shrink, "9. nine"), false).unwrap();
    let (out, _) = apply(shrink, &edit);
    assert_eq!(out, "8. eight\n   1. nine\n9. ten\n   - child");

    let custom_start = "5. five\n6. six\n7. seven";
    let edit = list_indent_edit(custom_start, cursor_at(custom_start, "6. six"), false).unwrap();
    let (out, _) = apply(custom_start, &edit);
    assert_eq!(out, "5. five\n   1. six\n6. seven");

    let with_child = "1. alpha\n2. beta\n   - sub\n3. gamma";
    let edit = list_indent_edit(with_child, cursor_at(with_child, "2. beta"), false).unwrap();
    let (out, sel) = apply(with_child, &edit);
    assert_eq!(out, "1. alpha\n   1. beta\n      - sub\n2. gamma");
    let back = list_indent_edit(&out, sel, true).unwrap();
    let (roundtrip, _) = apply(&out, &back);
    assert_eq!(roundtrip, with_child);

    assert_eq!(list_indent_edit("- only", 6..6, false), None);
    assert_eq!(list_indent_edit("- only", 6..6, true), None);
    assert_eq!(list_indent_edit("plain text", 5..5, false), None);
    assert_eq!(list_indent_edit("plain text", 5..5, true), None);
    assert_eq!(
        list_indent_edit(
            "```\n- in fence\n```",
            cursor_at("```\n- in fence\n```", "in fence"),
            false
        ),
        None
    );
}

#[test]
fn tab_and_shift_tab_respect_fenced_boundaries_blank_lines_inside_nested_fences_and_tab_markers() {
    let across_fence = "1. parent\n```\ncode\n```\n2. item";
    assert_eq!(
        list_indent_edit(across_fence, cursor_at(across_fence, "2. item"), false),
        None
    );
    let empty_after_fence = "1. parent\n```\ncode\n```\n   - ";
    let edit = shift_enter_edit(empty_after_fence, empty_after_fence.len()..empty_after_fence.len()).unwrap();
    let (out, _) = apply(empty_after_fence, &edit);
    assert_eq!(out, "1. parent\n```\ncode\n```\n");

    let blank_in_nested_fence = "- a\n- b\n  ```\n  x\n\n  y\n  ```";
    let edit = list_indent_edit(blank_in_nested_fence, cursor_at(blank_in_nested_fence, "- b"), false).unwrap();
    let (indented, sel) = apply(blank_in_nested_fence, &edit);
    assert_eq!(indented, "- a\n  - b\n    ```\n    x\n\n    y\n    ```");
    let back = list_indent_edit(&indented, sel, true).unwrap();
    let (restored, _) = apply(&indented, &back);
    assert_eq!(restored, blank_in_nested_fence);

    let tab_after_marker = "1.\tparent\n2.\tchild";
    let edit = list_indent_edit(tab_after_marker, cursor_at(tab_after_marker, "2.\tchild"), false).unwrap();
    let (out, _) = apply(tab_after_marker, &edit);
    assert_eq!(out, "1.\tparent\n      1.\tchild");

    let list_opened_fence = "- ```md\n1. inside\n```";
    assert_eq!(
        shift_enter_edit(list_opened_fence, cursor_at(list_opened_fence, "1. inside")),
        None
    );

    let widen_on_empty_exit = "9. a\n   - \n   - child\n10. b";
    let pos = "9. a\n   - ".len();
    let edit = shift_enter_edit(widen_on_empty_exit, pos..pos).unwrap();
    let (out, sel) = apply(widen_on_empty_exit, &edit);
    assert_eq!(out, "9. a\n10. \n    - child\n11. b");
    assert_eq!(sel, "9. a\n10. ".len().."9. a\n10. ".len());

    let preserve_earlier = "1. old\n1. same\n3. next";
    let edit = shift_enter_edit(preserve_earlier, cursor_at(preserve_earlier, "3. next")).unwrap();
    let (out, _) = apply(preserve_earlier, &edit);
    assert_eq!(out, "1. old\n1. same\n3. next\n4. ");

    let existing_four_space_sublist = "1. parent\n    1. child\n2. next";
    let edit = list_indent_edit(
        existing_four_space_sublist,
        cursor_at(existing_four_space_sublist, "2. next"),
        false,
    )
    .unwrap();
    let (out, _) = apply(existing_four_space_sublist, &edit);
    assert_eq!(out, "1. parent\n    1. child\n    2. next");

    let custom_nested_start = "1. a\n2. b\n   7. existing";
    let edit = list_indent_edit(custom_nested_start, cursor_at(custom_nested_start, "2. b"), false).unwrap();
    let (out, _) = apply(custom_nested_start, &edit);
    assert_eq!(out, "1. a\n   1. b\n      7. existing");
}

#[test]
fn tab_and_shift_tab_handle_multiline_selection_across_list_items() {
    let text = "1. alpha\n2. beta\n3. gamma\nparagraph";
    let sel_start = "1. alpha\n".len();
    let sel_end = "1. alpha\n2. beta\n3. gamma\n".len();
    let edit = list_indent_edit(text, sel_start..sel_end, false).unwrap();
    let (out, sel_after) = apply(text, &edit);
    assert_eq!(out, "1. alpha\n   1. beta\n   2. gamma\nparagraph");
    assert_eq!(&out[sel_after.clone()], "   1. beta\n   2. gamma\n");

    let back = list_indent_edit(&out, sel_after, true).unwrap();
    let (roundtrip, sel_back) = apply(&out, &back);
    assert_eq!(roundtrip, text);
    assert_eq!(&roundtrip[sel_back], "2. beta\n3. gamma\n");
}

#[test]
fn backtick_conveniences_wrap_autoclose_skip_over_with_trailing_ticks_and_allow_triple_fences() {
    let s = "hello world";
    let outcome = backtick_edit(s, 6..11).unwrap();
    assert!(!outcome.auto_closed);
    let (out, sel) = apply(s, &outcome.edit);
    assert_eq!(out, "hello `world`");
    assert_eq!(&out[sel], "world");

    let outcome1 = backtick_edit("", 0..0).unwrap();
    assert!(outcome1.auto_closed);
    let (buf1, sel1) = apply("", &outcome1.edit);
    assert_eq!(buf1, "``");
    assert_eq!(sel1, 1..1);

    let typed = "`code`";
    let skip = backtick_edit(typed, 5..5).unwrap();
    assert!(!skip.auto_closed);
    assert_eq!(skip.edit.range, 5..5);
    assert_eq!(skip.edit.replacement, "");
    assert_eq!(skip.edit.selection_after, 6..6);

    let with_trailing_unmatched = "`foo` unmatched`";
    let skip_trailing = backtick_edit(with_trailing_unmatched, 4..4).unwrap();
    assert_eq!(skip_trailing.edit.range, 4..4);
    assert_eq!(skip_trailing.edit.replacement, "");
    assert_eq!(skip_trailing.edit.selection_after, 5..5);

    let outcome2 = backtick_edit(&buf1, sel1).unwrap();
    let (buf2, sel2) = apply(&buf1, &outcome2.edit);
    assert_eq!(buf2, "``");
    assert_eq!(sel2, 2..2);
    assert_eq!(backtick_edit(&buf2, sel2), None);

    let inside_fence = "```rust\nlet x = 1;\n";
    assert_eq!(
        backtick_edit(inside_fence, inside_fence.len()..inside_fence.len()),
        None
    );

    let pair = "a `` b";
    let del = backspace_pair_edit(pair, 3..3).unwrap();
    let (out, sel) = apply(pair, &del);
    assert_eq!(out, "a  b");
    assert_eq!(sel, 2..2);
    assert_eq!(backspace_pair_edit("```", 2..2), None);
}

#[test]
fn markdown_runs_style_inline_blocks_fences_and_skip_drawer_commands() {
    let palette = Palette::default();
    let base_font = Font {
        family: crowbar_ui::FONT_UI.into(),
        ..Default::default()
    };
    let text_color: Hsla = rgb(palette.text).into();
    let muted_color: Hsla = rgb(syntax_muted_rgb(palette)).into();

    let text = "# Title\n> quote\n- **bold** *ital* ~~del~~ `code` a_b_c \\*esc\\*\n```rust\nlet x = 1;\n```";
    let styled = build_styled_composer(text, base_font.clone(), text_color, palette, None, &[], false);
    assert_eq!(styled.runs.iter().map(|r| r.len).sum::<usize>(), text.len());
    assert_eq!(styled.fenced_blocks, vec![3..6]);

    let run_at = |needle: &str| {
        let target = text.find(needle).unwrap();
        let mut off = 0;
        for run in &styled.runs {
            if off <= target && target < off + run.len {
                return run.clone();
            }
            off += run.len;
        }
        panic!("missing run for {needle}");
    };

    assert_eq!(run_at("# ").font.weight, FontWeight::BOLD);
    assert_eq!(run_at("# ").color, muted_color);
    assert_eq!(run_at("Title").font.weight, FontWeight::BOLD);
    assert_eq!(run_at("Title").color, text_color);

    assert_eq!(run_at("> ").color, muted_color);
    assert_eq!(run_at("quote").font.style, FontStyle::Italic);
    assert_eq!(run_at("quote").color, muted_color);

    assert_eq!(run_at("**").color, muted_color);
    assert_eq!(run_at("bold").font.weight, FontWeight::BOLD);
    assert_eq!(run_at("ital").font.style, FontStyle::Italic);
    assert!(run_at("del").strikethrough.is_some());

    let code_run = run_at("code");
    assert_eq!(code_run.font.family, palette.mono.font().family);
    assert!(code_run.background_color.is_some());
    assert_eq!(code_run.color, text_color);

    assert_eq!(run_at("a_b_c").font.style, FontStyle::Normal);
    assert_eq!(run_at("esc").font.style, FontStyle::Normal);

    let fenced_line = run_at("let x = 1;");
    assert_eq!(fenced_line.font.family, palette.mono.font().family);
    assert!(fenced_line.background_color.is_none());

    let cmd = "/model **bold** `code`";
    let skipped = build_styled_composer(cmd, base_font, text_color, palette, None, &[], true);
    assert_eq!(skipped.runs.len(), 1);
    assert_eq!(skipped.runs[0].len, cmd.len());
    assert!(skipped.fenced_blocks.is_empty());
}

#[test]
fn markdown_runs_preserve_utf8_boundaries_total_length_and_compose_with_spelling_and_ime() {
    let palette = Palette::default();
    let base_font = Font {
        family: crowbar_ui::FONT_UI.into(),
        ..Default::default()
    };
    let text_color: Hsla = rgb(palette.text).into();

    let samples = [
        "",
        "plain ASCII text",
        "🦀 **bold 🦀** *日本語* ~~éé~~ `code 🦀`",
        "1. **instalation** of `crate_name`\n   - *nested* ~~item~~\n> quoted **text**",
        "```rust\nlet emoji = \"🦀\";\n```\n**after**",
        "***both*** **nested *ital* bold** ``code with `tick` ``",
        "unclosed **bold *ital ~~strike `code",
        &"*a ".repeat(4096),
        &"`".repeat(2048),
    ];

    for text in samples {
        let mut boundaries: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        boundaries.push(text.len());

        let spell_marks: Vec<Range<usize>> = if boundaries.len() >= 6 {
            vec![boundaries[1]..boundaries[3], boundaries[4]..boundaries[5]]
        } else {
            Vec::new()
        };
        let ime_mark = (boundaries.len() >= 4).then(|| boundaries[1]..boundaries[3]);

        for (marked, marks) in [
            (None, &[][..]),
            (None, &spell_marks[..]),
            (ime_mark.clone(), &spell_marks[..]),
        ] {
            let styled = build_styled_composer(
                text,
                base_font.clone(),
                text_color,
                palette,
                marked.clone(),
                marks,
                false,
            );
            let total: usize = styled.runs.iter().map(|r| r.len).sum();
            assert_eq!(total, text.len());

            let mut off = 0;
            for run in &styled.runs {
                if !text.is_empty() {
                    assert!(run.len > 0);
                }
                assert!(text.is_char_boundary(off));
                off += run.len;
                assert!(text.is_char_boundary(off));

                if let Some(m) = &marked {
                    assert!(!run.underline.is_some_and(|u| u.wavy));
                    let run_start = off - run.len;
                    if run_start >= m.start && off <= m.end && run.len > 0 {
                        assert!(run.underline.is_some_and(|u| !u.wavy));
                    }
                }
            }

            if marked.is_none() {
                for mark in marks {
                    let mut covered = 0;
                    let mut pos = 0;
                    for run in &styled.runs {
                        let s = pos.max(mark.start);
                        let e = (pos + run.len).min(mark.end);
                        if e > s {
                            assert!(run.underline.is_some_and(|u| u.wavy));
                            covered += e - s;
                        }
                        pos += run.len;
                    }
                    assert_eq!(covered, mark.len());
                }
            }
        }
    }
}

#[test]
fn markdown_composer_colors_meet_contrast_across_all_themes_and_host_surfaces() {
    let mut palettes: Vec<(String, Palette)> = builtin::builtin_themes()
        .into_iter()
        .map(|t| (t.id, Palette::from_colors(&t.colors)))
        .collect();
    palettes.push((
        "studio-neutral".into(),
        Palette::from_colors(&crowbar_theme::ThemeColors::studio_neutral()),
    ));
    for (label, theme, studio) in [
        ("hc-dark", Theme::Dark, false),
        ("hc-light", Theme::Light, false),
        ("hc-studio", Theme::Dark, true),
    ] {
        let p = Palette::for_preferences(&Preferences {
            theme,
            studio,
            high_contrast: true,
            ..Default::default()
        });
        assert_eq!(p.contrast, ContrastMode::High);
        palettes.push((label.into(), p));
    }

    for (name, p) in palettes {
        let code_alpha = inline_code_alpha(p);
        let fenced_alpha = fenced_block_alpha(p);
        let muted = syntax_muted_rgb(p);
        let drawer_field = if p.is_dark() {
            crowbar_theme::mix(p.canvas, p.surface, 0.6)
        } else {
            p.elevated()
        };
        let question_field = if p.is_dark() {
            crowbar_theme::mix(p.canvas, p.surface, 0.55)
        } else {
            p.surface
        };

        for (surface_name, ground) in [
            ("canvas", p.canvas),
            ("surface", p.surface),
            ("surface_elevated", p.surface_elevated),
            ("drawer_field", drawer_field),
            ("question_field", question_field),
        ] {
            let code_bg = effective_tinted_rgb(ground, p, code_alpha);
            let fenced_bg = effective_tinted_rgb(ground, p, fenced_alpha);

            assert!(
                contrast_ratio(p.text, code_bg) >= 4.5,
                "{name} on {surface_name}: text vs inline code bg"
            );
            assert!(
                contrast_ratio(p.text, fenced_bg) >= 4.5,
                "{name} on {surface_name}: text vs fenced block bg"
            );
            assert!(
                contrast_ratio(muted, ground) >= 4.5,
                "{name} on {surface_name}: muted syntax vs ground"
            );
            assert!(
                contrast_ratio(muted, code_bg) >= 4.5,
                "{name} on {surface_name}: muted syntax vs inline code bg"
            );
        }
    }
}

struct FocusProbeWindow {
    before: FocusHandle,
    composer: Entity<Composer>,
    after: FocusHandle,
    accepted: Vec<String>,
    menu_took: usize,
    outdent_propagated: usize,
}

impl Render for FocusProbeWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &super::Take, _, _| {
                this.menu_took += 1;
            }))
            .on_action(cx.listener(|this, _: &super::Outdent, window, cx| {
                this.outdent_propagated += 1;
                window.focus_prev(cx);
            }))
            .child(div().id("before").tab_index(0).track_focus(&self.before))
            .child(div().w(px(320.)).child(self.composer.clone()))
            .child(div().id("after").tab_index(0).track_focus(&self.after))
    }
}

fn setup_composer_window(
    cx: &mut TestAppContext,
) -> (Entity<FocusProbeWindow>, Entity<Composer>, &mut VisualTestContext) {
    cx.update(bind);
    let composer = cx.new(|cx| {
        let mut c = Composer::new("Write", 4096, cx);
        c.is_thread_input = true;
        c
    });
    let (view, win) = cx.add_window_view(|window, cx| {
        let before = cx.focus_handle().tab_index(0).tab_stop(true);
        let after = cx.focus_handle().tab_index(0).tab_stop(true);
        cx.subscribe(&composer, |this: &mut FocusProbeWindow, _, event, _| {
            if let ComposerEvent::AcceptSuggestion(text) = event {
                this.accepted.push(text.clone());
            }
        })
        .detach();
        window.focus(&composer.focus_handle(cx), cx);
        FocusProbeWindow {
            before,
            composer: composer.clone(),
            after,
            accepted: Vec::new(),
            menu_took: 0,
            outdent_propagated: 0,
        }
    });
    win.simulate_resize(size(px(360.), px(400.)));
    win.run_until_parked();
    (view, composer, win)
}

#[gpui::test]
fn composer_keyboard_handles_list_continuation_indent_outdent_and_avoids_focus_traps(cx: &mut TestAppContext) {
    let (view, composer, win) = setup_composer_window(cx);

    composer.update(win, |c, cx| c.set_text("1. first", cx));
    win.simulate_keystrokes("shift-enter");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. first\n2. ");

    win.simulate_input("second");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. first\n2. second");

    win.simulate_keystrokes("tab");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. first\n   1. second");

    win.simulate_keystrokes("shift-tab");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. first\n2. second");

    win.simulate_keystrokes("shift-enter");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. first\n2. second\n3. ");
    win.simulate_keystrokes("shift-enter");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. first\n2. second\n");

    composer.update(win, |c, cx| c.set_text("- single item", cx));
    win.simulate_keystrokes("tab");
    win.update(|w, cx| {
        assert!(!composer.focus_handle(cx).is_focused(w));
        assert!(view.read(cx).before.is_focused(w) || view.read(cx).after.is_focused(w));
    });

    win.update(|w, cx| w.focus(&composer.focus_handle(cx), cx));
    win.simulate_keystrokes("shift-tab");
    win.update(|w, cx| {
        assert!(!composer.focus_handle(cx).is_focused(w));
        assert!(view.read(cx).before.is_focused(w) || view.read(cx).after.is_focused(w));
    });

    win.update(|w, cx| w.focus(&composer.focus_handle(cx), cx));
    composer.update(win, |c, cx| c.set_text("plain prose", cx));
    win.simulate_keystrokes("tab");
    win.update(|w, cx| {
        assert!(!composer.focus_handle(cx).is_focused(w));
        assert!(view.read(cx).before.is_focused(w) || view.read(cx).after.is_focused(w));
    });

    win.update(|w, cx| w.focus(&composer.focus_handle(cx), cx));
    composer.update(win, |c, cx| {
        c.set_text("", cx);
        c.set_suggestion(Some("suggested prompt".into()), cx);
    });
    win.simulate_keystrokes("tab");
    assert_eq!(view.read_with(win, |v, _| v.accepted.clone()), vec!["suggested prompt"]);
}

#[gpui::test]
fn composer_skips_list_continuation_during_ime_and_respects_max_len(cx: &mut TestAppContext) {
    let (_, composer, win) = setup_composer_window(cx);

    composer.update(win, |c, cx| c.set_text("- item", cx));
    win.update(|w, cx| {
        composer.update(cx, |c, cx| {
            c.replace_and_mark_text_in_range(None, "x", None, w, cx);
        });
    });
    win.simulate_keystrokes("shift-enter");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "- item\n");

    let (tight, tight_win) = cx.add_window_view(|w, cx| {
        let mut c = Composer::new("", 20, cx);
        c.set_text("1. aaaaa\n2. bbbbb\n3.", cx);
        c.move_to(8, cx);
        w.focus(&c.focus_handle(cx), cx);
        c
    });
    tight_win.simulate_resize(size(px(300.), px(200.)));
    tight_win.run_until_parked();
    assert_eq!(tight.read_with(tight_win, |c, _| c.text().len()), 20);
    tight_win.simulate_keystrokes("shift-enter");
    assert_eq!(tight.read_with(tight_win, |c, _| c.text()), "1. aaaaa\n2. bbbbb\n3.");
}

#[gpui::test]
fn composer_typing_backticks_wraps_pairs_only_deletes_fresh_pair_and_propagates_list_open(cx: &mut TestAppContext) {
    let (view, composer, win) = setup_composer_window(cx);

    composer.update(win, |c, cx| {
        c.set_text("check value", cx);
        c.move_to(6, cx);
        c.select_to(11, cx);
    });
    win.simulate_input("`");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "check `value`");

    composer.update(win, |c, cx| c.set_text("", cx));
    win.simulate_input("`");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "``");
    win.simulate_keystrokes("backspace");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "");

    composer.update(win, |c, cx| {
        c.set_text("`a``b`", cx);
        c.move_to(3, cx);
    });
    win.simulate_keystrokes("backspace");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "`a`b`");

    composer.update(win, |c, cx| c.set_text("", cx));
    win.simulate_input("`");
    win.simulate_input("foo");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "`foo`");
    win.simulate_input("`");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "`foo`");
    assert_eq!(composer.read_with(win, |c, _| c.state.cursor_offset()), 5);

    composer.update(win, |c, cx| c.set_text("", cx));
    win.simulate_input("`");
    win.simulate_input("`");
    win.simulate_input("`");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "```");

    composer.update(win, |c, cx| {
        c.set_text("1. a\n2. b", cx);
        c.list_open = true;
    });
    win.simulate_keystrokes("tab");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. a\n2. b");
    assert_eq!(view.read_with(win, |v, _| v.menu_took), 1);

    win.simulate_keystrokes("shift-tab");
    assert_eq!(composer.read_with(win, |c, _| c.text()), "1. a\n2. b");
    assert_eq!(view.read_with(win, |v, _| v.outdent_propagated), 1);
}

#[gpui::test]
fn the_composer_shapes_the_draft_at_the_selected_text_size(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    let (_, composer, win) = setup_composer_window(cx);
    for size in [11, 13, 20].map(|px| TextSize::new(px).unwrap()) {
        composer.update(win, |c, cx| {
            c.palette.ui = c.palette.ui.with_text_size(size);
            c.set_text("Compare `--version`", cx);
            cx.notify();
        });
        win.run_until_parked();
        composer.read_with(win, |c, _| {
            let line = &c.laid.lines[0].unwrapped_layout;
            assert_eq!(line.font_size, px(size.scale(super::TEXT_SIZE)));
        });
    }
}

#[gpui::test]
fn composer_markdown_styling_composes_with_spelling_and_paints_inline_code_and_fenced_backgrounds(
    cx: &mut TestAppContext,
) {
    fn vocab() -> Result<Checker, Unavailable> {
        Checker::for_tests(&["check", "the", "code", "and", "notes"])
    }
    let _updates = cx.update(|cx| install_for_tests(vocab, |_| Ok(()), cx));
    let (_, composer, win) = setup_composer_window(cx);
    composer.update(win, |c, cx| {
        c.check_spelling(IgnoredWords::default(), cx);
        c.set_text("**instalation** `code`\n```rust\nfn main() {}\n```", cx);
        c.move_to(0, cx);
    });
    win.simulate_resize(size(px(360.), px(600.)));
    win.run_until_parked();
    win.refresh().unwrap();

    win.update(|window, cx| {
        composer.update(cx, |c, _| {
            let text = ComposerText::new(c, window);
            assert_eq!(text.fenced_blocks, vec![1..4]);
            let bold_misspelled = text
                .runs
                .iter()
                .find(|r| r.font.weight == FontWeight::BOLD && r.underline.is_some_and(|u| u.wavy));
            assert!(bold_misspelled.is_some());
            let inline_bg = text.runs.iter().find_map(|r| r.background_color).unwrap();
            let fenced_bg = super::markdown_style::fenced_block_fill(c.palette);
            let quads = window.painted_quads();
            assert!(
                quads.iter().any(|q| q.background.as_solid() == Some(inline_bg)),
                "inline code background quad must be painted; got {quads:?}"
            );
            assert!(
                quads.iter().any(|q| q.background.as_solid() == Some(fenced_bg)),
                "fenced code block container quad must be painted; got {quads:?}"
            );
            assert!(c.laid.place(c.text().len()).is_some());
        });
    });

    composer.update(win, |c, cx| c.set_text("/model **bold**", cx));
    win.run_until_parked();
    win.update(|window, cx| {
        composer.update(cx, |c, _| {
            let text = ComposerText::new(c, window);
            assert_eq!(text.runs.len(), 1);
            assert_eq!(text.runs[0].font.weight, FontWeight::NORMAL);
        });
    });
}

fn item_bodies(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|line| {
            parse_list_line(line).map_or_else(|| line.trim().to_string(), |l| line[l.content_start..].to_string())
        })
        .collect()
}

fn assert_ordered_siblings_consecutive(text: &str) {
    let mut stack: Vec<(usize, Option<char>, u64)> = Vec::new();
    for line in text.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        let Some(parsed) = parse_list_line(line) else {
            if !line.starts_with(' ') && !line.starts_with('\t') {
                stack.clear();
            }
            continue;
        };
        while stack.last().is_some_and(|&(ind, _, _)| ind > parsed.indent_cols) {
            stack.pop();
        }
        match parsed.kind {
            ListKind::Bullet(_) => {
                if let Some(top) = stack.last_mut().filter(|(ind, _, _)| *ind == parsed.indent_cols) {
                    top.1 = None;
                } else {
                    stack.push((parsed.indent_cols, None, 1));
                }
            }
            ListKind::Ordered { number, delimiter, .. } => {
                if let Some(top) = stack.last_mut().filter(|(ind, _, _)| *ind == parsed.indent_cols) {
                    if top.1 == Some(delimiter) {
                        assert_eq!(number, top.2, "non-consecutive ordered list:\n{text}");
                        top.2 += 1;
                    } else {
                        top.1 = Some(delimiter);
                        top.2 = number + 1;
                    }
                } else {
                    stack.push((parsed.indent_cols, Some(delimiter), number + 1));
                }
            }
        }
    }
}

#[test]
fn property_list_indent_outdent_preserves_bodies_roundtrips_and_keeps_ordered_lists_consecutive() {
    let items = ["alpha", "beta", "gamma", "delta", "epsilon"];
    let mut seed: u64 = 0x1418_f00d_dead_beef;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    for _ in 0..200 {
        let count = 2 + (next_u64() as usize % 4);
        let ordered = (next_u64() & 1) == 0;
        let delim = if (next_u64() & 1) == 0 { '.' } else { ')' };
        let mut lines = Vec::with_capacity(count);
        for (i, body) in items.iter().take(count).enumerate() {
            if ordered {
                lines.push(format!("{}{delim} {body}", i + 1));
            } else {
                lines.push(format!("- {body}"));
            }
        }
        let doc = lines.join("\n");
        let target_line = 1 + (next_u64() as usize % (count - 1));
        let line_start: usize = lines[..target_line].iter().map(|l| l.len() + 1).sum();
        let cursor = line_start + lines[target_line].len();

        let bodies_before = item_bodies(&doc);
        let indent_edit = list_indent_edit(&doc, cursor..cursor, false).expect("non-first item indents");
        let (indented, sel_after_indent) = apply(&doc, &indent_edit);
        assert_eq!(item_bodies(&indented), bodies_before);
        assert_ordered_siblings_consecutive(&indented);

        let outdent_edit = list_indent_edit(&indented, sel_after_indent, true).expect("indented item outdents");
        let (restored, _) = apply(&indented, &outdent_edit);
        assert_eq!(restored, doc);
        assert_eq!(item_bodies(&restored), bodies_before);
        assert_ordered_siblings_consecutive(&restored);

        let split_edit = shift_enter_edit(&doc, cursor..cursor).expect("non-empty item continues");
        let (continued, _) = apply(&doc, &split_edit);
        assert_ordered_siblings_consecutive(&continued);
    }
}

#[test]
fn property_markdown_edits_and_runs_preserve_utf8_and_length_invariants_across_generated_inputs() {
    let tokens = [
        "1. ",
        "9. ",
        "10) ",
        "- ",
        "* ",
        "+ ",
        "- [ ] ",
        "- [x] ",
        "  ",
        "   ",
        "\t",
        "\n",
        "```rust\n",
        "```\n",
        "~~~\n",
        "`",
        "``",
        "**",
        "*",
        "_",
        "__",
        "~~",
        "# ",
        "> ",
        "word",
        "a_b",
        "🦀",
        "日本語",
        "é",
        "\\",
        " ",
    ];

    let mut seed: u64 = 0x5eed_1418_cafe_babe;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let palette = Palette::default();
    let base_font = Font {
        family: crowbar_ui::FONT_UI.into(),
        ..Default::default()
    };
    let text_color: Hsla = rgb(palette.text).into();

    for _ in 0..400 {
        let count = (next_u64() % 18) as usize;
        let mut text = String::new();
        for _ in 0..count {
            text.push_str(tokens[(next_u64() as usize) % tokens.len()]);
        }
        let mut bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        bounds.push(text.len());
        let a = bounds[(next_u64() as usize) % bounds.len()];
        let b = bounds[(next_u64() as usize) % bounds.len()];
        let sel = a.min(b)..a.max(b);

        let verify_edit = |edit: &TextEdit| {
            assert!(edit.range.start <= edit.range.end);
            assert!(edit.range.end <= text.len());
            assert!(text.is_char_boundary(edit.range.start));
            assert!(text.is_char_boundary(edit.range.end));
            let (after, sel_after) = apply(&text, edit);
            assert!(sel_after.start <= sel_after.end);
            assert!(sel_after.end <= after.len());
            assert!(after.is_char_boundary(sel_after.start));
            assert!(after.is_char_boundary(sel_after.end));
        };

        if let Some(edit) = shift_enter_edit(&text, sel.clone()) {
            verify_edit(&edit);
        }
        for outdent in [false, true] {
            if let Some(edit) = list_indent_edit(&text, sel.clone(), outdent) {
                verify_edit(&edit);
            }
        }
        if let Some(outcome) = backtick_edit(&text, sel.clone()) {
            verify_edit(&outcome.edit);
        }
        if let Some(edit) = backspace_pair_edit(&text, sel.clone()) {
            verify_edit(&edit);
        }

        let mark = (!sel.is_empty()).then_some(sel.clone());
        let marks = if sel.is_empty() { vec![] } else { vec![sel] };
        let line_count = text.split('\n').count();

        for (marked, spell) in [(None, &marks[..]), (mark, &[][..])] {
            let styled = build_styled_composer(&text, base_font.clone(), text_color, palette, marked, spell, false);
            let total: usize = styled.runs.iter().map(|r| r.len).sum();
            assert_eq!(total, text.len());
            let mut off = 0;
            for run in &styled.runs {
                if !text.is_empty() {
                    assert!(run.len > 0);
                }
                assert!(text.is_char_boundary(off));
                off += run.len;
                assert!(text.is_char_boundary(off));
            }
            for block in &styled.fenced_blocks {
                assert!(block.start < block.end);
                assert!(block.end <= line_count);
            }
        }
    }
}
