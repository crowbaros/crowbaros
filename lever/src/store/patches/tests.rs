use super::super::contains_base64_png_plain;
use super::*;
use proptest::prelude::*;
use proptest::sample::select;
use std::fmt::Write;

const PNG: &str = "[PNG image omitted]";
const JPEG: &str = "[JPEG image omitted]";

#[derive(Clone, Debug)]
struct Written {
    before: String,
    after: String,
}

fn same(text: impl Into<String>) -> Vec<Written> {
    let before = text.into();
    vec![Written {
        after: before.clone(),
        before,
    }]
}

fn pattern(expression: String) -> impl Strategy<Value = String> {
    proptest::string::string_regex(&expression).unwrap()
}

fn start() -> impl Strategy<Value = (&'static str, &'static str, &'static str)> {
    select(vec![
        ("", "iVBORw0KGgo", PNG),
        ("data:image/png;base64,", "iVBORw0KGgo", PNG),
        ("DATA:image/PNG;base64,", "iVBORw0KGgo", PNG),
        ("", "/9j/", JPEG),
        ("data:image/jpeg;base64,", "/9j/", JPEG),
        (r"data:image\/jpeg;base64,", r"\/9j\/", JPEG),
    ])
}

fn ordinary() -> impl Strategy<Value = Vec<Written>> {
    prop_oneof![
        select(vec![
            "foo".to_owned(),
            "+end".to_owned(),
            "}".to_owned(),
            String::new(),
            "==".to_owned(),
            "-".repeat(120),
            "=".repeat(120),
            "a line of words that is longer than most wrapped pictures are, é included".to_owned(),
            "starts with /9j/ or iVBORw0KGgo".to_owned(),
        ]),
        "[ -~]{0,19}",
    ]
    .prop_map(same)
}

fn within_a_line() -> impl Strategy<Value = Vec<Written>> {
    let picture = || {
        let end = prop_oneof![
            (
                select(vec!["=", "=="]),
                select(vec!["", "foo", "+end", r#"\n","next"#, "\"/>"])
            ),
            (Just(""), select(vec!["", ")", "\"/>", " end", "…"])),
        ];
        (start(), "[A-Za-z0-8+/]{48,160}", end)
    };
    (
        select(vec!["", "x ", "  \"icon\": \""]),
        picture(),
        proptest::option::of(picture()),
    )
        .prop_map(|(lead, first, second)| {
            let (mut before, mut after) = (lead.to_owned(), lead.to_owned());
            for (at, ((prefix, magic, placeholder), run, (padding, rest))) in
                std::iter::once(first).chain(second).enumerate()
            {
                let gap = if at == 0 { "" } else { " | " };
                write!(before, "{gap}{prefix}{magic}{run}{padding}{rest}").unwrap();
                write!(after, "{gap}{placeholder}{rest}").unwrap();
            }
            vec![Written { before, after }]
        })
}

fn wrapped() -> impl Strategy<Value = Vec<Written>> {
    (24..=100usize)
        .prop_flat_map(|width| {
            (
                select(vec!["", "url(", "icon: "]),
                start(),
                pattern(format!("[A-Za-z0-8+/]{{1,{}}}", width - 11)),
                proptest::collection::vec(pattern(format!("[A-Za-z0-8+/]{{{width}}}")), 2..5),
                prop_oneof![
                    Just(None),
                    pattern(format!("[A-Za-z0-8+/]{{0,{}}}={{0,2}}", width - 3)).prop_map(Some)
                ],
            )
        })
        .prop_map(|(lead, (prefix, magic, placeholder), first, mut lines, tail)| {
            if tail.is_none() {
                let last = lines.last_mut().unwrap();
                last.replace_range(last.len() - 2.., "==");
            }
            let opening = format!("{prefix}{magic}{first}");
            let kept = if opening.len() < placeholder.len() {
                &opening
            } else {
                placeholder
            };
            let mut written = vec![Written {
                after: format!("{lead}{kept}"),
                before: format!("{lead}{opening}"),
            }];
            written.extend(lines.into_iter().map(|before| Written {
                before,
                after: placeholder.to_owned(),
            }));
            written.extend(tail.into_iter().flat_map(same));
            written
        })
}

fn patch() -> impl Strategy<Value = (String, String)> {
    let changed = (
        select(vec!["+", "-", " "]),
        prop_oneof![3 => ordinary(), 2 => within_a_line(), 2 => wrapped()],
    )
        .prop_map(|(marker, mut lines)| {
            for line in &mut lines {
                line.before.insert_str(0, marker);
                line.after.insert_str(0, marker);
            }
            lines
        });
    let other = select(vec!["@@ -1,3 +1,9 @@", r"\ No newline at end of file"]).prop_map(same);
    (
        proptest::collection::vec(prop_oneof![9 => changed, 1 => other], 1..12),
        select(vec!["\n", "\r\n", "\r"]),
        any::<bool>(),
    )
        .prop_map(|(lines, ending, ended)| {
            let lines = lines.concat();
            let join = |side: fn(&Written) -> &str| {
                let mut text = lines.iter().map(side).collect::<Vec<_>>().join(ending);
                if ended {
                    text.push_str(ending);
                }
                text
            };
            (join(|line| &line.before), join(|line| &line.after))
        })
}

fn endings(text: &str) -> String {
    text.chars().filter(|c| matches!(c, '\r' | '\n')).collect()
}

fn marker(line: &str) -> Option<char> {
    line.chars().next().filter(|c| matches!(c, '+' | '-' | ' '))
}

proptest! {
    #[test]
    fn only_the_pictures_in_a_patch_are_replaced((before, after) in patch()) {
        prop_assert_eq!(strip_base64_images_from_patch(&before), after);
    }

    #[test]
    fn no_text_loses_a_line_or_keeps_a_picture(
        parts in proptest::collection::vec(
            prop_oneof![
                select(vec![
                    "\n", "\r\n", "\r", "\n+", "\n-", "\n ", "+", "=", "==", r"\n", r"\\n", r"\/", "\\", " ", "foo",
                    "iVBORw0KGgo", "/9j/", r"\/9j\/", "data:image/png;base64,", "…",
                ]).prop_map(str::to_owned),
                "[A-Za-z0-9+/_-]{1,80}",
            ],
            0..40,
        )
    ) {
        let before = parts.concat();
        let after = strip_base64_images_from_patch(&before);
        prop_assert_eq!(endings(&before), endings(&after));
        prop_assert!(after.len() <= before.len());
        for (old, new) in before.split(['\r', '\n']).zip(after.split(['\r', '\n'])) {
            prop_assert_eq!(marker(old), marker(new));
            let content = &new[marker(new).map_or(0, char::len_utf8)..];
            prop_assert!(!content.split('=').any(contains_base64_png_plain), "{}", new);
            if old.len() < MIN_WRAPPED_LINE {
                let start = find_next_image_magic(old).is_some();
                prop_assert!(start || old == new);
            }
        }
    }
}

#[test]
fn a_picture_goes_on_only_in_lines_that_plainly_belong_to_it() {
    let first = format!("+iVBORw0KGgo{}", "A".repeat(65));
    let full = "B".repeat(76);
    for (next, goes_on) in [
        (format!("+{full}"), true),
        (format!("+{}==", "B".repeat(74)), true),
        (format!("+{}", "/".repeat(76)), true),
        (format!("+{}", "B".repeat(75)), false),
        (format!("-{full}"), false),
        (format!(" {full}"), true),
        (format!("+ {full}"), false),
        (format!("+{full};"), false),
        (format!("+{full}(1)"), false),
        (format!("+{}", "a_long_name_".repeat(7)), false),
        (format!("+{}", r"hello\nworld\n".repeat(7)), false),
        (format!("+{}", "-".repeat(76)), false),
        (format!("+KEY={full}"), false),
        (format!("+\n+{full}"), false),
        (format!("@@ -9 +9 @@\n+{full}"), false),
    ] {
        let kept = if goes_on {
            format!("{}{PNG}", &next[..1])
        } else {
            next.clone()
        };
        assert_eq!(
            strip_base64_images_from_patch(&format!("{first}\n{next}\n+foo\n")),
            format!("+{PNG}\n{kept}\n+foo\n")
        );
        assert_eq!(
            strip_base64_images_from_patch(&format!("{first}==\n{next}")),
            format!("+{PNG}\n{next}")
        );
    }
}

#[test]
fn both_versions_of_an_edited_picture_are_replaced() {
    let row = |letter: &str| letter.repeat(64);
    let (first, tail) = (format!("iVBORw0KGgo{}", "A".repeat(53)), "Q".repeat(9));
    let before = format!(
        "@@ -1,7 +1,7 @@\n {first}\n {}\n-{}\n-{}\n-{tail}\n\\ No newline at end of file\n+{}\n+{}\n {}\n+{tail}\n foo\n",
        row("B"),
        row("C"),
        row("D"),
        row("E"),
        row("F"),
        row("G"),
    );
    let after = format!(
        "@@ -1,7 +1,7 @@\n {PNG}\n {PNG}\n-{PNG}\n-{PNG}\n-{tail}\n\\ No newline at end of file\n+{PNG}\n+{PNG}\n {PNG}\n+{tail}\n foo\n"
    );
    assert_eq!(strip_base64_images_from_patch(&before), after);
}

#[test]
fn a_small_picture_wrapped_inside_markup_is_replaced_and_the_markup_stays() {
    let picture = format!("iVBORw0KGgo{}==", "A".repeat(79));
    let tag = "+<img src=\"";
    for (at, last) in [(32, PNG.to_owned()), (47, picture[47..].to_owned())] {
        let (first, rest) = picture.split_at(at);
        assert_eq!(
            strip_base64_images_from_patch(&format!("{tag}data:image/png;base64,{first}\n+{rest}\">\n+foo\n")),
            format!("{tag}{PNG}\n+{last}\">\n+foo\n")
        );
    }
}

#[test]
fn a_mention_of_how_a_picture_starts_leaves_the_next_line() {
    for start in ["/9j/", "magic: /9j/", "iVBORw0KGgo"] {
        for next in [
            "ba7816bf".repeat(8),
            "libs/crowbar/protocol/fixtures/remote/v1/threads/list".into(),
        ] {
            let patch = format!("+{start}\n+{next}\n+foo\n");
            assert_eq!(strip_base64_images_from_patch(&patch), patch);
        }
    }
}

#[test]
fn words_after_padding_stay_on_the_line() {
    let short = "A".repeat(35);
    for (line, stored) in [
        (format!("+iVBORw0KGgo={}", "value".repeat(12)), None),
        (format!("+iVBORw0KGgo{short}=foo"), None),
        (format!("+iVBORw0KGgo{}", "=".repeat(60)), None),
        (format!("+iVBORw0KGgo{short}AA======"), Some(format!("+{PNG}===="))),
    ] {
        let stored = stored.unwrap_or_else(|| line.clone());
        assert_eq!(strip_base64_images_from_patch(&line), stored);
    }
}

#[test]
fn an_attribute_after_a_wrapped_picture_stays() {
    let rows = |width: usize| {
        let picture = format!("iVBORw0KGgo{}", "A".repeat(width * 4 - 11));
        let rows: Vec<_> = (0..4)
            .map(|row| format!("+{}\n", &picture[row * width..][..width]))
            .collect();
        rows.concat()
    };
    for next in ["maximumNumberOfRetries=\"3\"", "maximumNumberOfRetries')"] {
        assert_eq!(
            strip_base64_images_from_patch(&format!("{}+{next}\n", rows(22))),
            format!("{}+{next}\n", format!("+{PNG}\n").repeat(4))
        );
    }
}

#[test]
fn a_picture_with_a_very_short_first_line_is_replaced() {
    let picture = format!("iVBORw0KGgoAAAANSUhEUg{}==", "B".repeat(68));
    let (first, rest) = picture.split_at(16);
    for (lead, end) in [("", ""), ("<img src=\"data:image/png;name=dot.png;base64,", "\">")] {
        assert_eq!(
            strip_base64_images_from_patch(&format!("+{lead}{first}\n+{rest}{end}\n+foo\n")),
            format!("+{lead}{first}\n+{PNG}{end}\n+foo\n")
        );
    }
    let (first, rest) = picture.split_at(12);
    assert_eq!(
        strip_base64_images_from_patch(&format!("+{first}\n+{rest}\n")),
        format!("+{first}\n+{PNG}\n")
    );
}

#[test]
fn a_picture_in_one_version_says_nothing_about_the_other() {
    let path = "libs/crowbar/protocol/fixtures/remote/v1/threads/list";
    let rows = |marker: &str| format!("{marker}{}\n", "A".repeat(76)).repeat(2);
    let replaced = |marker: &str| format!("{marker}{JPEG}\n").repeat(2);
    for (before, after) in [
        (format!("-{path}\n{}", rows("+")), format!("-{path}\n{}", replaced("+"))),
        (format!("{}+{path}\n", rows("-")), format!("{}+{path}\n", replaced("-"))),
    ] {
        assert_eq!(
            strip_base64_images_from_patch(&format!(" magic: /9j/\n{before}")),
            format!(" magic: /9j/\n{after}")
        );
    }
}

#[test]
fn a_wrapped_picture_in_the_url_alphabet_is_replaced() {
    let row = "aB3-_xY9".repeat(9);
    assert_eq!(
        strip_base64_images_from_patch(&format!("+iVBORw0KGgo{}\n+{row}\n+{row}\n", &row[11..])),
        format!("+{PNG}\n").repeat(3)
    );
}

#[test]
fn a_mention_beside_a_path_or_another_start_is_told_apart() {
    for next in [
        "stripBase64ImagesFromPatch(text);",
        "SomeLongCamelCaseIdentifier;",
        "SOMEVERYLONGCONFIGKEYNAME=value",
    ] {
        let patch = format!("+// check /9j/path/to/some/fixture\n+{next}\n");
        assert_eq!(strip_base64_images_from_patch(&patch), patch);
    }
    let rows = format!("+{}\n", "A".repeat(64)).repeat(2);
    assert_eq!(
        strip_base64_images_from_patch(&format!("+iVBORw0KGgo/9j/\n{rows}")),
        format!("+iVBORw0KGgo/9j/\n+{PNG}\n+{PNG}\n")
    );
}
