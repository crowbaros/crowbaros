use super::*;
use proptest::{collection::vec, prelude::*, sample::select};

fn paths(reply: &str) -> Vec<String> {
    media_embeds(reply).into_iter().map(|embed| embed.path).collect()
}

fn encoded(path: &str) -> String {
    use std::fmt::Write as _;
    path.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || byte == b'/' {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02x}");
        }
        out
    })
}

#[test]
fn an_embed_gives_its_place_its_words_and_its_file() {
    let reply = "Hé.\n\n  ![The *new* menu](/home/alex/Videos/menu.webm)  \n\nDone.";
    let [embed] = &video_embeds(reply)[..] else {
        panic!("one embed");
    };
    assert_eq!(
        &reply[embed.range.clone()],
        "![The *new* menu](/home/alex/Videos/menu.webm)"
    );
    assert_eq!(embed.path, "/home/alex/Videos/menu.webm");
    assert_eq!(embed.file_name(), "menu.webm");
}

#[test]
fn a_destination_can_be_absolute_relative_a_file_address_or_in_angle_brackets() {
    let folder = Path::new("/work/Book");
    for (embed, file) in [
        ("![](/a/b.mp4)", "/a/b.mp4"),
        ("![Demo](out/b.MKV)", "/work/Book/out/b.MKV"),
        ("![Demo](./b.mov)", "/work/Book/./b.mov"),
        ("![Demo](b.m4v)", "/work/Book/b.m4v"),
        ("![Demo](file:///a/My%20%C3%A9t%C3%A9.mp4)", "/a/My été.mp4"),
        ("![Demo](FILE:///a/b.mp4)", "/a/b.mp4"),
        ("![Demo](</a/My video (1).mp4>)", "/a/My video (1).mp4"),
        ("![Demo](<file:///a/My video.mp4>)", "/a/My video.mp4"),
        ("![Demo](/a/take(1).mp4)", "/a/take(1).mp4"),
        (r"![Demo](/a/take\).mp4)", "/a/take).mp4"),
        ("![Demo](/a/100%.mp4)", "/a/100%.mp4"),
        ("![Demo](/a/b.mp4 \"The menu\")", "/a/b.mp4"),
        ("![Demo]( /a/b.mp4 )", "/a/b.mp4"),
        ("![Demo [1] `x]`](/a/b.mp4)", "/a/b.mp4"),
        (r"![Demo \] here](/a/b.mp4)", "/a/b.mp4"),
    ] {
        let found = video_embeds(embed);
        assert_eq!(found.len(), 1, "{embed}");
        assert_eq!(found[0].range, 0..embed.len(), "{embed}");
        assert_eq!(folder.join(&found[0].path), Path::new(file), "{embed}");
    }
}

#[test]
fn what_is_no_local_video_alone_on_its_line_is_left_as_it_is() {
    for reply in [
        "[Demo](/a/b.mp4)",
        "See ![Demo](/a/b.mp4)",
        "![Demo](/a/b.mp4) shows it.",
        "![Demo](/a/b.mp4) ![Demo](/a/c.mp4)",
        "- ![Demo](/a/b.mp4)",
        "> ![Demo](/a/b.mp4)",
        "# ![Demo](/a/b.mp4)",
        "| ![Demo](/a/b.mp4) |",
        r"\![Demo](/a/b.mp4)",
        "![Demo](/a/b.png)",
        "![Demo](/a/b)",
        "![Demo](/a/.mp4)",
        "![Demo](/a/b.mp4/)",
        "![Demo](/a/b.mp4#t=3)",
        "![Demo](/a/My video.mp4)",
        "![Demo](/a/b.mp4",
        "![Demo](</a/b.mp4)",
        "![Demo](</a/<b.mp4>)",
        "![Demo](/a/b.mp4 \"The menu)",
        "![Demo]",
        "![Demo] (/a/b.mp4)",
        "![Demo]()",
        "![Demo\nhere](/a/b.mp4)",
        "![",
        "![Demo](//host/b.mp4)",
        "![Demo](file://host/b.mp4)",
        "![Demo](file://localhost/a/b.mp4)",
        "![Demo](file:/a/b.mp4)",
        "![Demo](file:b.mp4)",
        "![Demo](file:////host/b.mp4)",
        "![Demo](file:///%2Fhost/b.mp4)",
        "![Demo](file:///a/%zz.mp4)",
        "![Demo](file:///a/%ff.mp4)",
        "![Demo](file:///a/%0Ab.mp4)",
        "![Demo](file:///a/%00b.mp4)",
        "![Demo](https://example.org/b.mp4)",
        r"![Demo](https\://example.org/b.mp4)",
        "![Demo](<https://example.org/b.mp4>)",
        "![Demo](smb://host/b.mp4)",
        "![Demo](data:video/mp4;base64,b.mp4)",
    ] {
        assert_eq!(video_embeds(reply), [], "{reply}");
    }
    let long = format!("![Demo](/{}.mp4)", "a".repeat(MAX_PATH_BYTES));
    assert_eq!(video_embeds(&long), []);
}

#[test]
fn an_embed_in_code_is_an_example_and_one_after_it_is_not() {
    for (reply, found) in [
        ("```\n![](/no.mp4)\n```\n![](/yes.mp4)", vec!["/yes.mp4"]),
        ("```md\n![](/no.mp4)\n\n![](/no.mp4)", vec![]),
        ("~~~~\n```\n~~~\n![](/no.mp4)\n~~~~\n![](/yes.mp4)", vec!["/yes.mp4"]),
        ("a `span\n![](/no.mp4)\nends` here\n![](/yes.mp4)", vec!["/yes.mp4"]),
        ("a ` alone\n![](/yes.mp4)", vec!["/yes.mp4"]),
        ("a ` alone\n\n![](/yes.mp4)\n\nb ` alone", vec!["/yes.mp4"]),
        ("an escaped \\` tick\n![](/yes.mp4)\nand another \\`", vec!["/yes.mp4"]),
        ("![a ` b](/no.mp4)\nends `", vec![]),
        (
            "1. Step:\n   ![](/one.mp4)\n2. Step:\n\n    ![](/two.mp4)",
            vec!["/one.mp4", "/two.mp4"],
        ),
        (
            "- Step:\n\n    ```\n\n    ![](/no.mp4)\n    ```\n    ![](/yes.mp4)",
            vec!["/yes.mp4"],
        ),
        (
            "- Step:\n\n    ```\n\n    ![](/no.mp4)\n\nAfter\n![](/yes.mp4)",
            vec!["/yes.mp4"],
        ),
        ("![](/one.mp4)\n![](/two.mp4)\r\n", vec!["/one.mp4", "/two.mp4"]),
        ("> a ` tick\n![](/yes.mp4)\n> another `", vec!["/yes.mp4"]),
        ("| a ` |\n![](/yes.mp4)\n| b ` |", vec!["/yes.mp4"]),
        ("# A ` tick\n![](/yes.mp4)\n# Another `", vec!["/yes.mp4"]),
    ] {
        assert_eq!(paths(reply), found, "{reply}");
    }
}

fn soup() -> impl Strategy<Value = String> {
    vec(
        select(vec![
            "![a](/v.mp4)",
            "![é](/a.png)\n",
            "![a](/v.mp4)\n",
            "![",
            "](",
            ")",
            "(",
            "<",
            ">",
            "[",
            "]",
            "/v.mp4",
            "file:///",
            "%C3%A9",
            "%",
            "\n",
            "\n\n",
            "\r\n",
            "`",
            "``",
            "```",
            "````",
            "~~~",
            "\\",
            "é",
            "word",
            " ",
            "    ",
            "\t",
            "- ",
            "1. ",
            "> ",
            "# ",
            "|",
            "\"",
            "\u{a0}",
        ]),
        0..32,
    )
    .prop_map(|pieces| pieces.concat())
}

/// A part of a reply that stands alone, and the file it embeds, if any.
fn part() -> impl Strategy<Value = (String, Option<String>)> {
    let name = "[a-zé ]{0,8}";
    let file = "[a-zé]{1,8}\\.(mp4|webm|mkv|mov|m4v|MP4|png|JPG|jpeg|WEBP)";
    prop_oneof![
        (name, file).prop_map(|(name, file)| (format!("![{name}](/a/{file})"), Some(format!("/a/{file}")))),
        (name, file).prop_map(|(name, file)| (format!("Look:\n![{name}](<{file}>)\nThere."), Some(file))),
        (name, file).prop_map(|(name, file)| (format!("![{name}](https://example.org/{file})"), None)),
        (name, file).prop_map(|(name, file)| (format!("[{name}](/a/{file})"), None)),
        (name, file).prop_map(|(name, file)| (format!("See ![{name}](/a/{file}) here."), None)),
        (name, file).prop_map(|(name, file)| (format!("```md\n\n![{name}](/a/{file})\n\n```"), None)),
        (name, file).prop_map(|(name, file)| (format!("~~~\n![{name}](/a/{file})\n~~~"), None)),
        (name, file).prop_map(|(name, file)| (format!("`![{name}](/a/{file})`"), None)),
        (name, file).prop_map(|(name, file)| (format!("Write ``a\n![{name}](/a/{file})\nb`` so."), None)),
        (name, file).prop_map(|(name, file)| (format!("> ![{name}](/a/{file})"), None)),
        name.prop_map(|words| (format!("A lone ` and {words}"), None)),
    ]
}

proptest! {
    #[test]
    fn every_range_is_one_whole_embed_alone_on_its_line(reply in soup()) {
        let mut past = 0;
        for embed in media_embeds(&reply) {
            prop_assert!(past <= embed.range.start && embed.range.start < embed.range.end);
            past = embed.range.end;
            let source = reply.get(embed.range.clone());
            prop_assert!(source.is_some_and(|s| s.starts_with("![") && s.ends_with(')') && !s.contains('\n')));
            let before = reply[..embed.range.start].rsplit('\n').next().unwrap();
            let after = reply[embed.range.end..].split('\n').next().unwrap();
            prop_assert!(before.trim().is_empty() && after.trim().is_empty());
            prop_assert!(is_video(Path::new(&embed.path)) ^ embed.is_picture());
        }
    }

    #[test]
    fn only_local_media_outside_code_are_found(parts in vec(part(), 0..8)) {
        let reply = parts.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join("\n\n");
        let files: Vec<_> = parts.into_iter().filter_map(|(_, file)| file).collect();
        prop_assert_eq!(paths(&reply), files);
    }

    #[test]
    fn text_after_a_finished_paragraph_changes_nothing_before_it(reply in soup(), later in soup()) {
        let mut found = media_embeds(&format!("{reply}\n\n{later}"));
        found.retain(|embed| embed.range.start < reply.len());
        prop_assert_eq!(found, media_embeds(&reply));
    }

    #[test]
    fn an_address_with_a_scheme_or_a_host_is_never_local_media(
        ext in "mp4|png|jpg|webp",
        scheme in "[A-Za-z][A-Za-z0-9+.-]{0,8}",
        rest in "/{0,3}[a-z@:/%.]{0,12}",
    ) {
        prop_assume!(!scheme.eq_ignore_ascii_case("file"));
        for destination in [format!("{scheme}:{rest}v.{ext}"), format!("//{rest}v.{ext}"), format!("file://{scheme}{rest}/v.{ext}")] {
            prop_assert_eq!(media_embeds(&format!("![a]({destination})")), []);
            prop_assert_eq!(media_embeds(&format!("![a](<{destination}>)")), []);
        }
    }

    #[test]
    fn every_name_a_file_can_have_can_be_embedded(name in "[^/\\p{Cc}]{1,24}") {
        let path = format!("/a/{name}.mp4");
        let escaped: String = path
            .chars()
            .flat_map(|c| c.is_ascii_punctuation().then_some('\\').into_iter().chain([c]))
            .collect();
        for embed in [format!("![a](file://{})", encoded(&path)), format!("![a](<{escaped}>)")] {
            prop_assert_eq!(paths(&embed), [path.clone()]);
        }
    }
}

#[test]
fn pictures_keep_their_own_labels_and_places_among_videos() {
    let text = "Before.\n![First \\] chart](file:///a/plot%201.PNG)\n![Clip](clip.mp4)\n![](<a b.jpeg>)\nAfter.";
    let found = media_embeds(text);
    let [first, clip, last] = &found[..] else {
        panic!("expected three embeds")
    };
    assert!(first.is_picture() && !clip.is_picture() && last.is_picture());
    assert_eq!(first.alt, "First ] chart");
    assert_eq!(first.path, "/a/plot 1.PNG");
    assert_eq!(last.alt, "");
    assert_eq!(&text[last.range.clone()], "![](<a b.jpeg>)");
    assert_eq!(video_embeds(text), std::slice::from_ref(clip));
}
