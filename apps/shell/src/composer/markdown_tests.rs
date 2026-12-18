// SPDX-License-Identifier: MIT

use std::ops::Range;

use crowbar_spelling::{Checker, IgnoredWords, Unavailable};
use crowbar_theme::{accessibility::ContrastMode, builtin, contrast_ratio};
use crowbar_ui::spelling::install_for_tests;
use gpui::{
    AppContext, Context, Entity, EntityInputHandler, FocusHandle, Focusable, Font, FontStyle, FontWeight, Hsla,
    TestAppContext, VisualTestContext, Window, div, point, prelude::*, px, rgb, size,
};

use super::{
    Composer, ComposerEvent, ComposerText, bind,
    markdown_edit::{ListTabOutcome, TextEdit, backspace_pair_edit, backtick_edit, list_indent_edit, shift_enter_edit},
    markdown_style::{
        build_styled_composer, composer_ground, effective_code_bg_rgb, effective_fenced_bg_rgb, syntax_muted_rgb,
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
    for (input, expected, expected_cursor_end) in [
        ("1. first", "1. first\n2. ", true),
        ("1) first", "1) first\n2) ", true),
        ("9. nine", "9. nine\n10. ", true),
        ("- alpha", "- alpha\n- ", true),
        ("* alpha", "* alpha\n* ", true),
        ("+ alpha", "+ alpha\n+ ", true),
        ("  - indented", "  - indented\n  - ", true),
        ("- [ ] todo", "- [ ] todo\n- [ ] ", true),
        ("- [x] done", "- [x] done\n- [ ] ", true),
        ("* [X] done", "* [X] done\n* [ ] ", true),
        ("1. [ ] step one", "1. [ ] step one\n2. [ ] ", true),
        ("1) [x] step one", "1) [x] step one\n2) [ ] ", true),
    ] {
        let len = input.len();
        let edit = shift_enter_edit(input, len..len).expect(input);
        let (out, sel) = apply(input, &edit);
        assert_eq!(out, expected, "input={input:?}");
        if expected_cursor_end {
            assert_eq!(sel, out.len()..out.len(), "input={input:?}");
        }
    }
}

#[test]
fn shift_enter_splits_mid_line_and_ignores_caret_inside_marker() {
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
fn shift_enter_exits_top_level_empty_item_and_outdents_nested_empty_item() {
    for empty in ["- ", "* ", "+ ", "1. ", "1) ", "- [ ] ", "- [x] ", "1. [ ] "] {
        let edit = shift_enter_edit(empty, empty.len()..empty.len()).expect(empty);
        let (out, sel) = apply(empty, &edit);
        assert_eq!(out, "", "empty={empty:?}");
        assert_eq!(sel, 0..0);
    }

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
    let ListTabOutcome::Edit(edit) = list_indent_edit(ordered, cursor_at(ordered, "2. be"), false) else {
        panic!("expected indent edit");
    };
    let (out1, sel1) = apply(ordered, &edit);
    assert_eq!(out1, "1. alpha\n   1. beta\n2. gamma");
    assert_eq!(sel1, "1. alpha\n   1. be".len().."1. alpha\n   1. be".len());

    let ListTabOutcome::Edit(edit2) = list_indent_edit(&out1, cursor_at(&out1, "2. gamma"), false) else {
        panic!("expected second indent edit");
    };
    let (out2, _) = apply(&out1, &edit2);
    assert_eq!(out2, "1. alpha\n   1. beta\n   2. gamma");

    let ListTabOutcome::Edit(outdent1) = list_indent_edit(&out2, cursor_at(&out2, "1. beta"), true) else {
        panic!("expected outdent edit");
    };
    let (out3, _) = apply(&out2, &outdent1);
    assert_eq!(out3, "1. alpha\n2. beta\n   1. gamma");

    let shrink = "8. eight\n9. nine\n10. ten\n    - child";
    let ListTabOutcome::Edit(edit) = list_indent_edit(shrink, cursor_at(shrink, "9. nine"), false) else {
        panic!("expected shrink edit");
    };
    let (out, _) = apply(shrink, &edit);
    assert_eq!(out, "8. eight\n   1. nine\n9. ten\n   - child");

    let custom_start = "5. five\n6. six\n7. seven";
    let ListTabOutcome::Edit(edit) = list_indent_edit(custom_start, cursor_at(custom_start, "6. six"), false) else {
        panic!("expected custom start indent");
    };
    let (out, _) = apply(custom_start, &edit);
    assert_eq!(out, "5. five\n   1. six\n6. seven");

    let with_child = "1. alpha\n2. beta\n   - sub\n3. gamma";
    let ListTabOutcome::Edit(edit) = list_indent_edit(with_child, cursor_at(with_child, "2. beta"), false) else {
        panic!("expected subtree indent");
    };
    let (out, sel) = apply(with_child, &edit);
    assert_eq!(out, "1. alpha\n   1. beta\n      - sub\n2. gamma");
    let ListTabOutcome::Edit(back) = list_indent_edit(&out, sel, true) else {
        panic!("expected subtree outdent");
    };
    let (roundtrip, _) = apply(&out, &back);
    assert_eq!(roundtrip, with_child);

    assert_eq!(list_indent_edit("- only", 6..6, false), ListTabOutcome::NoOp);
    assert_eq!(list_indent_edit("- only", 6..6, true), ListTabOutcome::NoOp);
    assert_eq!(list_indent_edit("plain text", 5..5, false), ListTabOutcome::NotOnList);
    assert_eq!(list_indent_edit("plain text", 5..5, true), ListTabOutcome::NotOnList);
    assert_eq!(
        list_indent_edit(
            "```\n- in fence\n```",
            cursor_at("```\n- in fence\n```", "in fence"),
            false
        ),
        ListTabOutcome::NotOnList
    );
}

#[test]
fn tab_and_shift_tab_handle_multiline_selection_across_list_items() {
    let text = "1. alpha\n2. beta\n3. gamma\nparagraph";
    let sel_start = "1. alpha\n".len();
    let sel_end = "1. alpha\n2. beta\n3. gamma\n".len();
    let ListTabOutcome::Edit(edit) = list_indent_edit(text, sel_start..sel_end, false) else {
        panic!("expected multiline indent");
    };
    let (out, sel_after) = apply(text, &edit);
    assert_eq!(out, "1. alpha\n   1. beta\n   2. gamma\nparagraph");
    assert_eq!(&out[sel_after.clone()], "   1. beta\n   2. gamma\n");

    let ListTabOutcome::Edit(back) = list_indent_edit(&out, sel_after, true) else {
        panic!("expected multiline outdent");
    };
    let (roundtrip, sel_back) = apply(&out, &back);
    assert_eq!(roundtrip, text);
    assert_eq!(&roundtrip[sel_back], "2. beta\n3. gamma\n");
}

#[test]
fn backtick_conveniences_wrap_autoclose_skip_over_and_allow_triple_fences() {
    let s = "hello world";
    let edit = backtick_edit(s, 6..11).unwrap();
    let (out, sel) = apply(s, &edit);
    assert_eq!(out, "hello `world`");
    assert_eq!(&out[sel], "world");

    let edit1 = backtick_edit("", 0..0).unwrap();
    let (buf1, sel1) = apply("", &edit1);
    assert_eq!(buf1, "``");
    assert_eq!(sel1, 1..1);

    let typed = "`code`";
    let skip = backtick_edit(typed, 5..5).unwrap();
    assert_eq!(skip.range, 5..5);
    assert_eq!(skip.replacement, "");
    assert_eq!(skip.selection_after, 6..6);

    let edit2 = backtick_edit(&buf1, sel1).unwrap();
    let (buf2, sel2) = apply(&buf1, &edit2);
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
fn markdown_composer_colors_meet_contrast_across_all_themes_studio_and_high_contrast() {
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
        let ground = composer_ground(p);
        let code_bg = effective_code_bg_rgb(p);
        let fenced_bg = effective_fenced_bg_rgb(p);
        let muted = syntax_muted_rgb(p);

        assert!(contrast_ratio(p.text, code_bg) >= 4.5, "{name}: text vs inline code bg");
        assert!(
            contrast_ratio(p.text, fenced_bg) >= 4.5,
            "{name}: text vs fenced block bg"
        );
        assert!(
            contrast_ratio(muted, ground) >= 4.5,
            "{name}: muted syntax vs composer ground"
        );
        assert!(
            contrast_ratio(muted, code_bg) >= 4.5,
            "{name}: muted syntax vs inline code bg"
        );
    }
}

struct FocusProbeWindow {
    before: FocusHandle,
    composer: Entity<Composer>,
    after: FocusHandle,
    accepted: Vec<String>,
    menu_took: usize,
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
            .on_action(cx.listener(|_, _: &super::Outdent, window, cx| {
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
        }
    });
    win.simulate_resize(size(px(360.), px(400.)));
    win.run_until_parked();
    (view, composer, win)
}

#[gpui::test]
fn composer_keyboard_handles_list_continuation_indent_outdent_and_tab_focus_fallback(cx: &mut TestAppContext) {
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

    composer.update(win, |c, cx| c.set_text("plain prose", cx));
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
fn composer_typing_backticks_wraps_selection_and_supports_fences_and_list_open_priority(cx: &mut TestAppContext) {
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
}

#[gpui::test]
fn composer_markdown_styling_composes_with_spelling_and_renders_fenced_blocks(cx: &mut TestAppContext) {
    fn vocab() -> Result<Checker, Unavailable> {
        Checker::for_tests(&["check", "the", "code", "and", "notes"])
    }
    let _updates = cx.update(|cx| install_for_tests(vocab, |_| Ok(()), cx));
    let (_, composer, win) = setup_composer_window(cx);
    composer.update(win, |c, cx| {
        c.check_spelling(IgnoredWords::default(), cx);
        c.set_text("**instalation** `code`\n```rust\nfn main() {}\n```", cx);
    });
    win.run_until_parked();
    win.draw(point(px(0.), px(0.)), size(px(360.), px(400.)), |_, _| {
        div().w(px(360.)).child(composer.clone())
    });

    win.update(|window, cx| {
        composer.update(cx, |c, _| {
            let text = ComposerText::new(c, window);
            assert_eq!(text.fenced_blocks, vec![1..4]);
            let bold_misspelled = text
                .runs
                .iter()
                .find(|r| r.font.weight == FontWeight::BOLD && r.underline.is_some_and(|u| u.wavy));
            assert!(
                bold_misspelled.is_some(),
                "expected bold misspelled word with wavy underline"
            );
            assert!(text.runs.iter().any(|r| r.background_color.is_some()));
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
            if let ListTabOutcome::Edit(edit) = list_indent_edit(&text, sel.clone(), outdent) {
                verify_edit(&edit);
            }
        }
        if let Some(edit) = backtick_edit(&text, sel.clone()) {
            verify_edit(&edit);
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
