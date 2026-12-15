// SPDX-License-Identifier: MIT
use super::Prose;

fn words(format: Prose, text: &str) -> Vec<&str> {
    let ranges = format.words(text, &[]);
    assert!(ranges.windows(2).all(|w| w[0].end <= w[1].start));
    ranges.into_iter().map(|r| &text[r]).collect()
}

#[test]
fn returns_only_the_exact_utf8_bytes_a_correction_may_replace() {
    let text = "‘don’t’, 'can't' — cafe\u{301}👩🏽‍💻instalation… 🦀yes! “l’esprit”";
    assert_eq!(
        words(Prose::Plain, text),
        ["don’t", "can't", "cafe\u{301}", "instalation", "yes", "l’esprit"]
    );
    let mut corrected = text.to_owned();
    corrected.replace_range(Prose::Plain.words(text, &[])[3].clone(), "installation");
    assert_eq!(
        corrected,
        "‘don’t’, 'can't' — cafe\u{301}👩🏽‍💻installation… 🦀yes! “l’esprit”"
    );
}

#[test]
fn leaves_technical_fragments_alone() {
    let text = "See https://example.org/a?q=word&b=c, www.example.org/x or name+tag@example.org. \
                Open /usr/bin/test ../folder/notes.txt ~/drafts C:\\tmp\\file .env README.md \
                --no-build --arg=value -x snake_case camelCase requestID X509 a::method. End.";
    assert_eq!(words(Prose::Plain, text), ["See", "or", "Open", "End"]);
}

#[test]
fn drawer_commands_skills_quoted_paths_and_opaque_ranges_preserve_surrounding_prose() {
    assert_eq!(
        words(Prose::Drawer, "$review the instalation notes in README.md"),
        ["the", "instalation", "notes", "in"]
    );
    let text = r#"/fix $my-skill check @"/a folder/one \"two\".md" near @file please"#;
    assert_eq!(words(Prose::Drawer, text), ["check", "near", "please"]);
    let text = "Keep the private span here.\nAnd prose.";
    let eligible = Prose::Drawer.words(text, &[10..18, 27..30]);
    assert_eq!(
        eligible.into_iter().map(|r| &text[r]).collect::<Vec<_>>(),
        ["Keep", "the", "here", "prose"]
    );
}

#[test]
fn reads_visible_markdown_labels_and_skips_markup_destinations_and_code() {
    let text = "# **Title** and _emphasis_.\r\n\
                [a **link**](folder/(target) \"with title\") [second][ref]\n\
                [ref]: path \"skip title\"\n\
                ![alt text](picture.png) `inline code` ``other ` code``\n\
                <span class=\"x\">visible</span> &amp; <!-- hidden\ntext --> done";
    assert_eq!(
        words(Prose::Markdown, text),
        [
            "Title", "and", "emphasis", "a", "link", "second", "alt", "text", "visible", "done"
        ]
    );
}

#[test]
fn multiline_inline_code_and_balanced_or_escaped_destinations_end_at_the_right_delimiter() {
    let text = "Read ``a ` b\nc`` [label](first\\)part\n(second)) after.\n\n    code here\nNext";
    assert_eq!(words(Prose::Markdown, text), ["Read", "label", "after", "Next"]);
}

#[test]
fn matching_fences_require_the_marker_width_and_a_bare_closing_line() {
    for format in [Prose::Plain, Prose::Drawer, Prose::Markdown] {
        let text = "before\n ````rs\n```\n~~~~\n```` trailing\nhidden\n````` \r\nafter\n~~~\ncode";
        assert_eq!(words(format, text), ["before", "after"]);
    }
    assert_eq!(words(Prose::Markdown, "> ~~~sh\n> hidden\n> ~~~\nVisible"), ["Visible"]);
}

#[test]
fn structured_spans_cannot_turn_the_rest_of_the_draft_into_code() {
    let text = "Before\n``` 🦀\nAfter\nAnd after";
    let ranges = Prose::Drawer.words(text, &[7..13, 7..12, 42..99, 1..1]);
    assert_eq!(
        ranges.into_iter().map(|r| &text[r]).collect::<Vec<_>>(),
        ["Before", "After", "And", "after"]
    );
}

#[test]
fn exclusions_end_at_each_side_of_the_protected_span() {
    let text = "Keep🦀going and élan.";
    let crab = 4..8;
    let ranges = Prose::Drawer.words(text, std::slice::from_ref(&crab));
    assert_eq!(
        ranges.into_iter().map(|r| &text[r]).collect::<Vec<_>>(),
        ["Keep", "going", "and", "élan"]
    );
}

#[test]
fn link_titles_can_hold_parentheses_and_reference_definitions_can_span_lines() {
    for text in [
        r#"[label](url "a ) hidden") after"#,
        "[label](url 'unmatched (') after",
        "[label](<one)two> \"a ( title\") after",
        "[label](url \"a\n) hidden\") after",
        "[label][ref]\n[ref]:\n  destination\n  \"hidden title\"\nafter",
        "[label][ref]\n[ref]: path\n   (a title)\nafter",
        "[label][ref]\n[ref]: path \"title\"\nafter",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["label", "after"], "{text}");
    }
}

#[test]
fn list_fences_and_indented_lookalikes_do_not_expose_code_or_hide_later_prose() {
    for text in [
        "- ~~~rust\n  hidden\n  ~~~\nVisible",
        "1. ```rust\n   hidden\n   ```\nVisible",
        "```\n    ```\nsecret\n```\nVisible",
        "> 1. ~~~\n>    secret\n>    ~~~\nVisible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["Visible"], "{text}");
    }
}

#[test]
fn mixed_case_names_quoted_paths_and_code_elements_stay_out_of_prose() {
    let text = "See HTTPServer and \"/some folder/a file\" beside <code>unseen</code> here.";
    assert_eq!(words(Prose::Markdown, text), ["See", "and", "beside", "here"]);
}

#[test]
fn emoji_variation_selectors_are_never_part_of_the_next_word() {
    let text = "❤️thanks ✔️yes ☺️fine 👍🏽great";
    assert_eq!(words(Prose::Plain, text), ["thanks", "yes", "fine", "great"]);
}

#[test]
fn indentation_continues_a_paragraph_or_list_but_starts_code_after_a_blank() {
    let text = "- item\n    - nested itme here\n\nparagraph\n    continued paragrph\n\n    skip this code\nEnd";
    assert_eq!(
        words(Prose::Markdown, text),
        [
            "item",
            "nested",
            "itme",
            "here",
            "paragraph",
            "continued",
            "paragrph",
            "End"
        ]
    );
}

#[test]
fn markdown_footnotes_preserve_their_prose_and_skip_the_reference_key() {
    let text = "A note[^source].\n\n[^source]: The note wrods";
    assert_eq!(words(Prose::Markdown, text), ["A", "note", "The", "note", "wrods"]);
}

#[test]
fn comparisons_and_backslash_escapes_cannot_swallow_text_or_open_code() {
    let text = "Check x < 10 and `a > b` for mistakes.\nUse \\` then \\*fix\\* this.";
    for format in [Prose::Drawer, Prose::Markdown] {
        assert_eq!(
            words(format, text),
            ["Check", "x", "and", "for", "mistakes", "Use", "then", "fix", "this"]
        );
        assert_eq!(words(format, "See x<word `a > b` after"), ["See", "x", "word", "after"]);
        assert_eq!(words(format, "Check C:\\folder\\notes here"), ["Check", "here"]);
    }
}

#[test]
fn a_colon_after_another_link_does_not_start_a_definition() {
    let text = "[link][id]: check this\n[See docs](https://example.org) and [note]: here";
    assert_eq!(
        words(Prose::Markdown, text),
        ["link", "check", "this", "See", "docs", "and", "note", "here"]
    );
}

#[test]
fn list_continuations_keep_their_own_fence_margin_and_literal_quote_markers() {
    for text in [
        "- item\n    ~~~rust\n    code\n    ~~~\n\nVisible",
        "- item\n\n    ~~~rust\n    code\n    ~~~\n\nVisible",
        "1. item\n   ~~~\n   > output\n   hidden\n   ~~~\nVisible",
        "> - item\n>     ~~~sh\n>     > output\n>     ~~~\nVisible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["item", "Visible"], "{text}");
    }
    let text = "- ~~~sh\n  > output\n  hidden\n  ~~~\nVisible";
    assert_eq!(words(Prose::Markdown, text), ["Visible"]);
}

#[test]
fn unfinished_inline_elements_end_at_a_blank_line_while_blocks_continue() {
    for format in [Prose::Markdown, Prose::Drawer] {
        for tag in ["code", "pre"] {
            let text = format!("Use the <{tag}> tag here.\n\nLater paragraph wrods.\n\nEnd");
            assert_eq!(
                words(format, &text),
                ["Use", "the", "Later", "paragraph", "wrods", "End"]
            );
        }
        let text = "1. ```python\n   >>> print(\"hidden\")\n   ```\nNext step prose";
        assert_eq!(words(format, text), ["Next", "step", "prose"]);
    }
    for text in [
        "<pre>\ncode\n\nstill code\n</pre>\nVisible",
        "<!--\ncomment\n\ncomment -->\nVisible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["Visible"]);
    }
    let text = "Paragraph\n    ```\n    more\n\nEnd";
    assert_eq!(words(Prose::Markdown, text), ["Paragraph", "End"]);
}

#[test]
fn matching_fences_can_close_at_their_opening_indent_in_every_format() {
    for format in [Prose::Plain, Prose::Drawer] {
        let text = "    ```rust\n    hidden\n    ```\nVisible";
        assert_eq!(words(format, text), ["Visible"]);
    }
    for format in [Prose::Markdown, Prose::Drawer] {
        for text in [
            "-     ```rust\n      hidden\n      ```\nVisible",
            "> - ~~~rust\n>   hidden\n>\n>   hidden\n>   ~~~\n> Visible",
            "> `unfinished\n>\n> Visible",
        ] {
            assert_eq!(words(format, text), ["Visible"], "{text}");
        }
    }
}

#[test]
fn excluded_blank_lines_end_inline_code_in_both_line_endings() {
    for end in ["\n", "\r\n"] {
        let text = format!("`code{end}{end}Visible");
        let blank = 5 + end.len()..5 + 2 * end.len();
        let words = Prose::Drawer.words(&text, std::slice::from_ref(&blank));
        assert_eq!(words.into_iter().map(|r| &text[r]).collect::<Vec<_>>(), ["Visible"]);
    }
}

#[test]
fn letter_like_and_keycap_emoji_are_outside_a_correction_on_either_side() {
    for emoji in ["ℹ️", "1️⃣", "#️⃣", "🅰️", "❤️", "👩🏽‍💻"] {
        let mut text = format!("{emoji}instalation{emoji}");
        let ranges = Prose::Drawer.words(&text, &[]);
        assert_eq!(ranges.len(), 1, "{text}");
        text.replace_range(ranges[0].clone(), "installation");
        assert_eq!(text, format!("{emoji}installation{emoji}"));
    }
}

#[test]
fn a_quote_marker_indented_as_code_is_literal() {
    for text in [
        "    > output\n    hidden\n\nVisible",
        ">     > output\n>     hidden\n>\nVisible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["Visible"]);
    }
}

#[test]
fn inline_comment_openers_do_not_hide_following_paragraphs() {
    for opener in ["Type", "- Type", "> Type"] {
        let text = format!("{opener} <!-- to open a comment.\n\nLater paragraph.\n\n# Heading");
        assert_eq!(words(Prose::Markdown, &text), ["Type", "Later", "paragraph", "Heading"]);
    }
}

#[test]
fn headings_rules_and_html_code_have_distinct_boundaries() {
    for opener in ["## Example", "Example\n* * *", "Example\n---"] {
        let text = format!("{opener}\n    hidden code\n\nVisible");
        assert_eq!(words(Prose::Markdown, &text), ["Example", "Visible"]);
    }
    for name in ["pre", "code", "script", "style"] {
        let text = format!("<{name} class=\"example\">hidden\nsecret</{name}>\nVisible");
        assert_eq!(words(Prose::Markdown, &text), ["Visible"]);
    }
}

#[test]
fn tab_stops_count_towards_the_margin_of_list_fences() {
    for format in [Prose::Drawer, Prose::Markdown] {
        for text in [
            "- ```go\n\tcode\n  ```\nVisible",
            "-\t```go\n\tcode\n\t```\nVisible",
            "- entry\n\t~~~\n\thidden\n\t~~~\nVisible",
        ] {
            let expected = if text.starts_with("- entry") {
                &["entry", "Visible"][..]
            } else {
                &["Visible"]
            };
            assert_eq!(words(format, text), expected, "{text}");
        }
    }
}

#[test]
fn block_context_stays_with_its_quote() {
    for text in [
        "> - item\n>\n    indented code\nVisible",
        "> - item\n\n    indented code\nVisible",
        "> - item\n> <pre>\n> hidden\n>\n> hidden\n> </pre>\nVisible",
        "> - item\n> <!--\n> hidden\n>\n> hidden\n> -->\nVisible",
        "> - item\n> <pre>\n> hidden\nVisible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["item", "Visible"], "{text}");
    }
}

#[test]
fn greater_than_signs_in_protected_text_do_not_open_quotes() {
    for (open, close) in [("<pre>", "</pre>"), ("<!--", "-->"), ("<code>", "</code>"), ("`", "`")] {
        for quote in ["", "> "] {
            let text =
                format!("{quote}{open}\n{quote}>>> print('instalation')\n{quote}hidden\n{quote}{close}\nVisible");
            assert_eq!(words(Prose::Markdown, &text), ["Visible"], "{text}");
        }
    }
}

#[test]
fn ordinary_prose_after_a_label_is_not_a_link_definition() {
    for format in [Prose::Drawer, Prose::Markdown] {
        assert_eq!(
            words(format, "[TODO]: fix the instalation"),
            ["TODO", "fix", "the", "instalation"]
        );
        assert_eq!(words(format, "[ref]:\nfix these wrods"), ["fix", "these", "wrods"]);
        assert_eq!(
            words(format, "[ref]: path\n\"Hello,\" she said."),
            ["Hello", "she", "said"]
        );
        assert_eq!(words(format, "[ref]: <a long path> 'title text'\nVisible"), ["Visible"]);
    }
}

#[test]
fn tag_attributes_cannot_end_tags_or_open_code() {
    for format in [Prose::Drawer, Prose::Markdown] {
        for text in [
            r#"<span title="a > mistkae">visible</span>"#,
            "<span title='a > mistkae ` more'>visible</span>",
            "<span data-a = \"a `\" data-b='a < b'>visible</span>",
            "<code title='a > b'>hidden</code>visible",
        ] {
            assert_eq!(words(format, text), ["visible"], "{text}");
        }
    }
}

#[test]
fn list_items_can_contain_blockquotes_with_code_fences() {
    for text in [
        "- > ~~~\n  > hidden\n  > ~~~\nVisible",
        "> - > ```rs\n>   > hidden\n>   > ```\nVisible",
        "10. > ~~~\n    > hidden\n    > ~~~\nVisible",
        "- > - ~~~\n  >   hidden\n  >   ~~~\nVisible",
        "- > ~~~\n  > hidden\n> Visible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["Visible"], "{text}");
    }
}

#[test]
fn reference_identifiers_can_span_lines_and_contain_escaped_brackets() {
    for text in [
        "[visible][private\nkey]\n\n[private key]: /target",
        "[visible][private\\] another\nkey]",
        "[visible][multi\npart\nkey]",
        "[visible][private\nkey] and more",
    ] {
        let expected = if text.ends_with("more") {
            &["visible", "and", "more"][..]
        } else {
            &["visible"]
        };
        assert_eq!(words(Prose::Markdown, text), expected, "{text}");
    }
}

#[test]
fn a_new_blockquote_outside_a_list_starts_its_own_context() {
    for text in [
        "- > item\n> ~~~\n> hidden\n> ~~~\n> Visible",
        "- > item\n> ~~~\n> hidden\n> ~~~\nVisible",
        "- > item\n  > ~~~\n  > hidden\n  > ~~~\n> ~~~\n> hidden\n> ~~~\nVisible",
        "10. > item\n> ```rs\n> hidden\n> ```\nVisible",
        "> - > item\n> > ~~~\n> > hidden\n> > ~~~\n> Visible",
        "- > item\n  > ~~~\n> ~~~\n> hidden\n> ~~~\nVisible",
    ] {
        assert_eq!(words(Prose::Markdown, text), ["item", "Visible"], "{text}");
    }
}

#[test]
fn an_unfinished_reference_identifier_stops_at_a_heading() {
    assert_eq!(
        words(Prose::Markdown, "text ][ oops\n# Heading mistkae"),
        ["text", "Heading", "mistkae"]
    );
}
