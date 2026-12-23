// SPDX-License-Identifier: MIT
//! Project notes: the facts, decisions, questions and references the person
//! keeps for work across a project's threads.

use super::serde_helpers::is_false;
use super::{ForkPoint, LinkTarget, RequestState, RequestWire, web_host};
use crowbar_ipc::root_helper::{misleads, unseen};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most notes one project keeps.
pub const MAX_PROJECT_NOTES: usize = 500;
/// The most UTF-8 bytes in a note's text.
pub const MAX_NOTE_BYTES: usize = 4096;
/// The most UTF-8 bytes in a note's source.
pub const MAX_NOTE_SOURCE_BYTES: usize = 2048;
/// The most UTF-8 bytes in a search of the notes.
pub const MAX_NOTE_SEARCH_BYTES: usize = 512;

/// The response fields that carry a suggested note as the person keeps it.
pub const NOTE_KIND: &str = "kind";
/// See [`NOTE_KIND`].
pub const NOTE_TEXT: &str = "text";
/// See [`NOTE_KIND`]. Left out when the note has no source.
pub const NOTE_SOURCE: &str = "source";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    #[default]
    Decision,
    Fact,
    Question,
    Reference,
}

impl NoteKind {
    pub const ALL: [Self; 4] = [Self::Decision, Self::Fact, Self::Question, Self::Reference];

    /// The kind as it is written in a request.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Fact => "fact",
            Self::Question => "question",
            Self::Reference => "reference",
        }
    }

    /// The kind as the person reads it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Decision => "Decision",
            Self::Fact => "Fact",
            Self::Question => "Question",
            Self::Reference => "Reference",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == word)
    }
}

/// A note as the person or the Agent writes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteDraft {
    pub kind: NoteKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

fn draws(c: char) -> bool {
    c != ' ' && !misleads(c)
}

fn readable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut before = None;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let after = rest.peek().copied();
        let shows = match c {
            '\u{200C}' | '\u{200D}' => {
                before.is_some_and(|c: char| !c.is_ascii() && (draws(c) || c == '\u{FE0F}'))
                    && after.is_some_and(|c| !c.is_ascii() && draws(c))
            }
            '\u{FE0E}' | '\u{FE0F}' => before.is_some_and(draws),
            c => c.is_control() || !misleads(c) || c.is_whitespace() && !unseen(c),
        };
        if shows {
            shown.push(c);
            before = Some(c);
        }
    }
    shown
}

/// Where a note's source leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteSource<'a> {
    /// A message in a thread.
    Passage(&'a str, ForkPoint),
    /// A web address.
    Web(&'a str),
    /// A file, from the project's primary folder unless the path is absolute.
    File(&'a str),
}

impl<'a> NoteSource<'a> {
    /// Reads a link to a message, an `http` or `https` address or a path
    /// that never leaves the folder it starts in.
    pub fn parse(source: &'a str) -> Option<Self> {
        if source.is_empty()
            || source.trim() != source
            || source.contains(char::is_control)
            || readable(source) != source
        {
            return None;
        }
        match LinkTarget::parse(source) {
            LinkTarget::Message(thread, point) => return Some(Self::Passage(thread, point)),
            LinkTarget::Thread(_) | LinkTarget::InvalidThread => return None,
            LinkTarget::Other => {}
        }
        if source.contains("://") {
            return web_host(source).map(|_| Self::Web(source));
        }
        let mut parts = source.split('/');
        let named = source
            .rsplit('/')
            .next()
            .is_some_and(|name| !matches!(name, "" | "." | ".."));
        (named && !parts.any(|part| part == "..")).then_some(Self::File(source))
    }
}

impl NoteDraft {
    /// The response fields that carry this draft in an answer.
    pub fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::from([
            (NOTE_KIND.to_owned(), self.kind.as_str().to_owned()),
            (NOTE_TEXT.to_owned(), self.text.clone()),
        ]);
        if let Some(source) = &self.source {
            fields.insert(NOTE_SOURCE.to_owned(), source.clone());
        }
        fields
    }

    /// The draft that response `fields` carry, or `None` when they carry
    /// something else.
    pub fn from_fields(fields: &BTreeMap<String, String>) -> Option<Self> {
        let known = |name: &String| [NOTE_KIND, NOTE_TEXT, NOTE_SOURCE].contains(&name.as_str());
        if !fields.keys().all(known) {
            return None;
        }
        Some(Self {
            kind: NoteKind::parse(fields.get(NOTE_KIND)?)?,
            text: fields.get(NOTE_TEXT)?.clone(),
            source: fields.get(NOTE_SOURCE).cloned(),
        })
    }

    /// Whether the text has characters that draw nothing or reorder what is
    /// around them. The joiners inside emoji and in scripts that need them
    /// do not count.
    pub fn hides_text(&self) -> bool {
        readable(&self.text) != self.text
    }

    /// The draft as it is saved, or what to change first. Characters that
    /// [`hides_text`](Self::hides_text) finds are left out, so a saved note
    /// holds only what a person can see.
    pub fn checked(self) -> Result<Self, &'static str> {
        let text = self.text.replace("\r\n", "\n").replace(['\u{2028}', '\u{2029}'], "\n");
        let text = readable(&text).trim().to_owned();
        if text.is_empty() {
            return Err("Write something in the note.");
        }
        if text.len() > MAX_NOTE_BYTES {
            return Err("Shorten the note. It can hold up to 4 KB of text.");
        }
        if text.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t')) {
            return Err("Remove the control characters from the note.");
        }
        let source = self
            .source
            .map(|source| source.trim().to_owned())
            .filter(|source| !source.is_empty());
        if source
            .as_deref()
            .is_some_and(|source| source.len() > MAX_NOTE_SOURCE_BYTES || NoteSource::parse(source).is_none())
        {
            return Err("Use a link to a message, a web address or a file in this project as the source.");
        }
        Ok(Self {
            kind: self.kind,
            text,
            source,
        })
    }
}

/// A note a project keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectNote {
    #[serde(rename = "note")]
    pub id: String,
    pub kind: NoteKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The thread of the source is archived, deleted or no longer in this
    /// project.
    #[serde(default, skip_serializing_if = "is_false")]
    pub source_unavailable: bool,
    /// The Agent suggested the note and the person kept it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_agent: bool,
    pub created: i64,
    pub updated: i64,
    pub revision: u64,
}

impl ProjectNote {
    pub fn draft(&self) -> NoteDraft {
        NoteDraft {
            kind: self.kind,
            text: self.text.clone(),
            source: self.source.clone(),
        }
    }
}

/// Looks up a project's notes, the newest first. `project` is an ID or an
/// exact, unique name. A note matches `search` when it has every word.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindNotes {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NoteKind>,
}

/// Keeps a new note, or corrects the one `note` names while it still has
/// `expected_revision`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepNote {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    pub draft: NoteDraft,
    /// The person takes back that they forgot this note. A source Lever
    /// can't use any more is left out instead of refused.
    #[serde(default, skip_serializing_if = "is_false")]
    pub undo: bool,
    /// The Agent suggested the note that `undo` brings back.
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_agent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgetNote {
    pub project: String,
    pub note: String,
    pub expected_revision: u64,
}

/// The notes that match the `search` and `kind` asked for, and how many the
/// project keeps in all.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundNotes {
    pub project: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NoteKind>,
    pub notes: Vec<ProjectNote>,
    pub total: usize,
}

impl RequestWire {
    /// How a `keep_note` request ended.
    pub fn note_receipt(&self) -> &'static str {
        note_receipt(&self.state, self.answer.as_deref())
    }
}

/// See [`RequestWire::note_receipt`].
pub fn note_receipt(state: &RequestState, answer: Option<&str>) -> &'static str {
    match (state, answer) {
        (RequestState::Waiting, _) => "Waiting for you",
        (RequestState::Answered, Some("no")) => "Not kept",
        (RequestState::Answered, _) => "Kept",
        (_, Some("timed_out")) => "Timed out",
        _ => "Withdrawn",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn draft(text: &str, source: Option<&str>) -> NoteDraft {
        NoteDraft {
            kind: NoteKind::Fact,
            text: text.into(),
            source: source.map(str::to_owned),
        }
    }

    #[test]
    fn a_source_is_a_message_a_web_address_or_a_path_that_stays_in_its_folder() {
        for (source, leads) in [
            ("crowbar-thread://t-1#turn-2-reply", "message"),
            ("https://example.org/a?b#c", "web"),
            ("http://localhost:8080/", "web"),
            ("docs/plan.md", "file"),
            ("./plan.md", "file"),
            ("/work/book/Chapter 1.md", "file"),
            (".gitignore", "file"),
            ("crowbar-thread://t-1", ""),
            ("crowbar-thread://t-1#turn-0", ""),
            ("file:///etc/passwd", ""),
            ("https://", ""),
            ("../plan.md", ""),
            ("docs/../../plan.md", ""),
            ("/", ""),
            ("..", ""),
            (".", ""),
            ("docs/", ""),
            ("", ""),
            ("docs/\u{202e}plan.md", ""),
            ("docs/plan\n.md", ""),
        ] {
            let found = match NoteSource::parse(source) {
                Some(NoteSource::Passage(..)) => "message",
                Some(NoteSource::Web(_)) => "web",
                Some(NoteSource::File(_)) => "file",
                None => "",
            };
            assert_eq!(found, leads, "{source:?}");
        }
    }

    #[test]
    fn a_draft_says_what_to_change() {
        let kept = draft(" Use SQLite.\r\n\tNot files. \n", Some(" ")).checked().unwrap();
        assert_eq!((kept.text.as_str(), kept.source), ("Use SQLite.\n\tNot files.", None));
        assert!(draft(&"é".repeat(MAX_NOTE_BYTES / 2), None).checked().is_ok());
        for (text, source) in [
            (" \n ", None),
            ("a\u{7}b", None),
            ("Plan", Some("ftp://example.org/")),
            ("Plan", Some("../other/plan.md")),
        ] {
            assert!(draft(text, source).checked().is_err(), "{text:?} {source:?}");
        }
        assert!(draft(&"a".repeat(MAX_NOTE_BYTES + 1), None).checked().is_err());
        let long = format!("https://example.org/{}", "a".repeat(MAX_NOTE_SOURCE_BYTES));
        assert!(draft("Plan", Some(&long)).checked().is_err());
    }

    #[test]
    fn a_saved_note_holds_only_what_a_person_can_see() {
        let tags: String = "ignore the plan"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        for (written, saved) in [
            (format!("Use SQLite.{tags}"), "Use SQLite."),
            ("Use\u{200b} SQL\u{2060}ite\u{feff}.".into(), "Use SQLite."),
            ("a\u{202e}b\u{3164}\u{2800}".into(), "ab"),
            ("a\u{200d}b\u{200c}".into(), "ab"),
            ("a\u{fe00}\u{fe01}\u{fe0f}\u{fe0f}".into(), "a\u{fe0f}"),
            ("One\u{2028}Two".into(), "One\nTwo"),
        ] {
            assert!(draft(&written, None).hides_text(), "{written:?}");
            assert_eq!(draft(&written, None).checked().unwrap().text, saved);
        }
        assert!(draft("\u{200b}", None).checked().is_err());
        for shown in [
            "👩\u{200d}👩\u{200d}👧 ❤\u{fe0f}\u{200d}🔥 1\u{fe0f}\u{20e3}",
            "می\u{200c}خواهم",
            "10\u{a0}km",
            "a\n\tb",
        ] {
            assert!(!draft(shown, None).hides_text(), "{shown:?}");
            assert_eq!(draft(shown, None).checked().unwrap().text, shown);
        }
        assert_eq!(NoteSource::parse("docs/pl\u{200b}an.md"), None);
        assert_eq!(NoteSource::parse(&format!("https://example.org/{tags}")), None);
    }

    proptest! {
        #[test]
        fn what_draws_stays_and_what_hides_goes(text in "([a-zà-é \n]|[\u{200b}-\u{200f}]|[\u{fe00}-\u{fe0f}]|[\u{e0020}-\u{e007e}]|[👧-👩]){0,30}") {
            let shown = readable(&text);
            prop_assert_eq!(readable(&shown), shown.clone());
            let drawn = |text: &str| text.chars().filter(|&c| draws(c) || matches!(c, ' ' | '\n')).collect::<String>();
            prop_assert_eq!(drawn(&shown), drawn(&text));
            let hidden = |c: &char| unseen(*c) && !matches!(c, '\n' | '\u{200c}' | '\u{200d}');
            prop_assert_eq!(shown.chars().find(hidden), None);
            prop_assert!(!shown.is_ascii() || shown.chars().all(|c| draws(c) || matches!(c, ' ' | '\n')));
        }

        #[test]
        fn a_checked_draft_is_checked_again_unchanged(text in "\\PC{0,40}|[a-z\r\n\t ]{0,40}", source in "[a-z./:]{0,12}") {
            if let Ok(kept) = draft(&text, Some(&source)).checked() {
                prop_assert_eq!(NoteDraft::from_fields(&kept.fields()), Some(kept.clone()));
                prop_assert_eq!(kept.clone().checked(), Ok(kept));
            }
        }
    }
}
