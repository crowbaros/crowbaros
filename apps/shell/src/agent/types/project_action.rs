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
    Lost(String),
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

pub(crate) fn plain_output(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' if chars.next_if_eq(&'[').is_some() => {
                for ch in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
            }
            '\r' if chars.peek() == Some(&'\n') => {}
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
        assert_eq!(plain_output("\u{1b}[32mok\u{1b}[0m\r\n1%\r2%\r\n\n"), "ok\n1%\n2%");
        assert_eq!(plain_output("a\u{202e}b\u{7}\tc"), "ab\tc");
    }

    proptest! {
        #[test]
        fn shown_output_never_holds_a_character_that_can_hide_or_reorder_text(text in any::<String>()) {
            let shown = plain_output(&text);
            prop_assert!(shown.len() <= text.len());
            prop_assert!(!shown.chars().any(|ch| ch != '\n' && ch != '\t' && UpdateProject::unsafe_character(ch)));
        }
    }
}
