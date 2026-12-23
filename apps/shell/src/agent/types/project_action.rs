// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{ProjectCopyLocation, UpdateProject};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SavedAction {
    pub(crate) project: String,
    pub(crate) project_name: String,
    pub(crate) script_id: String,
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) command: String,
    pub(crate) copies: Vec<ProjectCopyLocation>,
    pub(crate) revision: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RunFailure {
    Refused(String),
    Changed(String),
    Lost(String),
}

impl RunFailure {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Refused(message) | Self::Changed(message) | Self::Lost(message) => message,
        }
    }
}

impl SavedAction {
    pub(crate) fn destination<'a>(&'a self, copy: Option<&'a str>) -> &'a str {
        copy.unwrap_or(&self.folder)
    }

    pub(crate) fn offers(&self, copy: Option<&str>) -> bool {
        copy.is_none_or(|path| self.copies.iter().any(|copy| copy.path == path))
    }

    pub(crate) fn review(&self, copy: Option<&str>) -> [String; 3] {
        let place = if copy.is_some() && self.offers(copy) {
            "Copy"
        } else {
            "Folder"
        };
        [
            format!("Project · {}", self.project_name),
            format!("{place} · {}", self.destination(copy)),
            format!("Command · {}", self.command),
        ]
    }
}

#[cfg(any(test, feature = "gallery"))]
impl SavedAction {
    pub(crate) fn sample(project: &str, id: &str, folder: &str) -> Self {
        Self {
            project: project.into(),
            project_name: "Book".into(),
            script_id: id.into(),
            name: "Build PDF".into(),
            folder: folder.into(),
            command: "make book".into(),
            copies: Vec::new(),
            revision: "current".into(),
        }
    }
}

fn after_escape(text: &str) -> &str {
    let skip = |from: usize, range: std::ops::RangeInclusive<char>| {
        text[from..]
            .find(|ch: char| !range.contains(&ch))
            .map_or(text.len(), |at| from + at)
    };
    let ends = |from: usize, range: std::ops::RangeInclusive<char>| {
        from + usize::from(text[from..].starts_with(|ch: char| range.contains(&ch)))
    };
    let end = match text.chars().next() {
        Some('[') => ends(skip(skip(1, '0'..='?'), ' '..='/'), '@'..='~'),
        Some(']' | 'P' | 'X' | '^' | '_') => {
            let body = &text[1..];
            let at = body.find(|ch: char| ch.is_control()).unwrap_or(body.len());
            match &body.as_bytes()[at..] {
                [0x07, ..] => at + 2,
                [0x1b, b'\\', ..] => at + 3,
                _ => 1,
            }
        }
        _ => ends(skip(0, ' '..='/'), '0'..='~'),
    };
    &text[end..]
}

pub(crate) fn plain_output(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        match ch {
            '\u{1b}' => rest = after_escape(rest),
            '\r' if rest.starts_with('\n') => {}
            '\r' => out.push('\n'),
            '\n' | '\t' => out.push(ch),
            _ if UpdateProject::unsafe_character(ch) => {}
            _ => out.push(ch),
        }
    }
    out.truncate(out.trim_end().len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn terminal_codes_and_carriage_returns_leave_readable_lines() {
        for (text, shown) in [
            ("\u{1b}[32mok\u{1b}[0m\r\n1%\r2%\r\n\n", "ok\n1%\n2%"),
            ("a\u{202e}b\u{7}\tc", "ab\tc"),
            ("\u{1b}]0;make book\u{7}ok", "ok"),
            (
                "\u{1b}]8;;https://example.org\u{1b}\\Read more\u{1b}]8;;\u{1b}\\.",
                "Read more.",
            ),
            ("\u{1b}(Bok\u{1b}7\u{1b}=!", "ok!"),
            ("\u{1b}[31\nnext line\nlast", "\nnext line\nlast"),
            ("\u{1b}[31é", "é"),
            ("\u{1b}]0;never closed\nnext", "0;never closed\nnext"),
            ("\u{1b}\nnext\u{1b}", "\nnext"),
            ("\u{1b}[0m\u{7}\u{1b}]0;title\u{7}", ""),
        ] {
            assert_eq!(plain_output(text), shown, "{text:?}");
        }
    }

    fn part() -> impl Strategy<Value = (String, String)> {
        let hidden = |code: String| (code, String::new());
        prop_oneof![
            "[ -~é第\n]{1,12}".prop_map(|text| (text.clone(), text)),
            "\u{1b}\\[[0-?]{0,6}[ -/]{0,2}[@-~]".prop_map(hidden),
            "\u{1b}[\\]PX^_][ -~é]{0,12}(\u{7}|\u{1b}\\\\)".prop_map(hidden),
            "\u{1b}[ -/]{0,2}[0-OQ-WYZ`-~]".prop_map(hidden),
            "\u{1b}\\[[0-?]{0,6}[ -/]{0,2}[\n第]".prop_map(|text| {
                let kept = text.chars().last().into_iter().collect();
                (text, kept)
            }),
            "\u{1b}[\\]PX^_][ -~é]{0,12}\n".prop_map(|text| {
                let kept = text.chars().skip(2).collect();
                (text, kept)
            }),
        ]
    }

    proptest! {
        #[test]
        fn text_outside_a_terminal_code_always_shows_and_a_whole_code_never_does(
            parts in prop::collection::vec(part(), 0..12)
        ) {
            let (raw, kept): (String, String) = parts.into_iter().unzip();
            prop_assert_eq!(plain_output(&raw), kept.trim_end());
        }

        #[test]
        fn shown_output_never_holds_a_character_that_can_hide_or_reorder_text(text in any::<String>()) {
            let shown = plain_output(&text);
            prop_assert!(shown.len() <= text.len());
            prop_assert!(!shown.chars().any(|ch| ch != '\n' && ch != '\t' && UpdateProject::unsafe_character(ch)));
        }
    }
}
