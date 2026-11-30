//! What an app sent, as plain text. The service tells apps it takes no
//! markup, and many send it anyway: every tag is removed, a link keeps its
//! words and loses where it points, and the entities markup uses are read as
//! the characters they stand for. Then the text is bounded and cleaned as the
//! shell will check it again ([`crowbar_ipc::notifications::clean_text`]).

use crowbar_ipc::notifications::{MAX_APP_NAME, MAX_BODY, MAX_SUMMARY, clean_text};

/// The longest entity read, `&#x10FFFF;` with room to spare.
const MAX_ENTITY: usize = 12;

/// An app's name, a summary, and a body, as a card may show them.
pub fn app_name(text: &str) -> String {
    clean_text(&strip_markup(text), MAX_APP_NAME, false)
}

pub fn summary(text: &str) -> String {
    clean_text(&strip_markup(text), MAX_SUMMARY, false)
}

pub fn body(text: &str) -> String {
    clean_text(&strip_markup(text), MAX_BODY, true)
}

/// `text` with every tag removed and entities read. `<br>` and the end of a
/// paragraph become line breaks. A `<` that starts no tag, or a tag left
/// open, is kept as text, as is an `&` that starts no entity.
pub fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // Whether a `>` is still ahead. Once none is, no later `<` can start a
    // tag, so the text is not searched again for each: one pass, however
    // many `<` an app sends.
    let mut closes_ahead = true;
    while let Some(c) = rest.chars().next() {
        if c == '<' && closes_ahead {
            match tag_at(rest) {
                Tag::Found(tag, after) => {
                    if matches!(tag.as_str(), "br" | "br/" | "/p" | "/div") {
                        out.push('\n');
                    }
                    rest = after;
                    continue;
                }
                Tag::Unclosed => closes_ahead = false,
                Tag::Text => {}
            }
        }
        if c == '&'
            && let Some((decoded, after)) = entity_at(rest)
        {
            out.push(decoded);
            rest = after;
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// What a `<` starts.
enum Tag<'a> {
    /// A tag: its name, lowercased, with a leading `/` for a closing tag,
    /// and what follows it.
    Found(String, &'a str),
    /// What could start a tag, but no `>` follows anywhere.
    Unclosed,
    /// No tag: what follows it cannot start one.
    Text,
}

/// What the `<` `text` starts with starts.
fn tag_at(text: &str) -> Tag<'_> {
    let inner = &text[1..];
    let Some(first) = inner.chars().next() else {
        return Tag::Text;
    };
    if !(first.is_ascii_alphabetic() || matches!(first, '/' | '!' | '?')) {
        return Tag::Text;
    }
    let Some(end) = inner.find('>') else {
        return Tag::Unclosed;
    };
    let name: String = inner[..end]
        .split(|c: char| c.is_whitespace())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    Tag::Found(name, &inner[end + 1..])
}

/// The character the entity `text` starts with stands for, and what follows
/// it; `None` if it starts no entity this reads.
fn entity_at(text: &str) -> Option<(char, &str)> {
    let end = text
        .get(1..)?
        .char_indices()
        .take(MAX_ENTITY)
        .find(|(_, c)| *c == ';')?
        .0
        + 1;
    let name = &text[1..end];
    let decoded = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)?
        }
    };
    Some((decoded, &text[end + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_and_a_link_keeps_only_its_words() {
        assert_eq!(strip_markup("<b>Build</b> <i>done</i>"), "Build done");
        assert_eq!(
            strip_markup("See <a href=\"https://example.org/x\">the log</a>."),
            "See the log."
        );
        assert_eq!(strip_markup("<img src=\"x.png\" alt=\"pic\"/>Hello"), "Hello");
        assert_eq!(strip_markup("one<br>two<br/>three"), "one\ntwo\nthree");
        assert_eq!(strip_markup("<p>one</p><p>two</p>"), "one\ntwo\n");
        assert_eq!(strip_markup("<!-- note -->text"), "text");
        assert_eq!(strip_markup("<U>loud</U>"), "loud");
    }

    #[test]
    fn a_less_than_sign_that_starts_no_tag_is_text() {
        assert_eq!(strip_markup("a < b and c > d"), "a < b and c > d");
        assert_eq!(strip_markup("x<3"), "x<3");
        assert_eq!(strip_markup("open <b never closed"), "open <b never closed");
        assert_eq!(strip_markup("<"), "<");
        assert_eq!(strip_markup("<a <b> c"), " c");
        assert_eq!(strip_markup("<a x<b y"), "<a x<b y");
    }

    #[test]
    fn many_tags_left_open_are_read_in_one_pass() {
        // Searched again from each `<`, this took tens of seconds; the
        // bound on what a card shows comes only after.
        for open in ["<a", "<a&amp;"] {
            let text = open.repeat(400_000);
            let started = std::time::Instant::now();
            let stripped = strip_markup(&text);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "{:?}",
                started.elapsed()
            );
            assert!(stripped.starts_with("<a"));
        }
    }

    #[test]
    fn entities_are_read_and_unknown_ones_kept() {
        assert_eq!(
            strip_markup("Tom &amp; Jerry &lt;3 &quot;hi&quot; &apos;"),
            "Tom & Jerry <3 \"hi\" '"
        );
        assert_eq!(strip_markup("&#65;&#x42;&#X43;"), "ABC");
        assert_eq!(
            strip_markup("&copy; &bogus; & alone &#xZZ; &#1114112;"),
            "&copy; &bogus; & alone &#xZZ; &#1114112;"
        );
        assert_eq!(strip_markup("&amp"), "&amp");
        // A decoded `<b>` is text, not a tag, and is not stripped again.
        assert_eq!(strip_markup("&lt;b&gt;"), "<b>");
    }

    #[test]
    fn what_entities_hide_is_cleaned_after_they_are_read() {
        assert_eq!(summary("Bell&#7;&#x202E;txt.exe"), "Belltxt.exe");
        assert_eq!(body("a&#10;b"), "a\nb");
        assert_eq!(summary("a&#10;b"), "a b");
    }

    #[test]
    fn each_part_is_bounded() {
        assert_eq!(app_name(&"n".repeat(500)).chars().count(), MAX_APP_NAME);
        assert_eq!(summary(&"s".repeat(500)).chars().count(), MAX_SUMMARY);
        assert_eq!(body(&"b".repeat(50_000)).chars().count(), MAX_BODY);
        assert!(body(&"b".repeat(50_000)).ends_with('…'));
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        for text in [
            "&",
            "&#",
            "&#;",
            "<<<>>>",
            "<\u{e9}>",
            "&\u{e9}\u{e9}\u{e9};",
            "<a\u{1F600}>x",
        ] {
            let _ = body(text);
        }
    }
}
