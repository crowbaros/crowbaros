use crowbar_ipc::cgroup::is_valid_thread_cgroup_name;
use crowbar_ipc::root_helper::misleads;
use serde::{Deserialize, Serialize};

const MAX_DESCRIPTION: usize = 80;
const MAX_NAME: usize = 40;
const MAX_ABOUT: usize = 600;
const MAX_NOTES: usize = 3;
const MAX_NOTE: usize = 160;
const MAX_WORDS: usize = 12;
const WORD_LENGTH: std::ops::RangeInclusive<usize> = 2..=24;

/// What people see of an app: the `[app]` table of its recipe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    /// The app's name as people know it, such as `Google Chrome`.
    pub name: String,
    /// The group of the catalog it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Group>,
    /// Who publishes the release, such as `Google`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    /// More than its one line says, in paragraphs a blank line parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// What to know before installing it, such as what does not work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Lowercase words that find it besides its name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
    /// The app's own page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Whether its icon needs a light plate behind it on a dark theme.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plate: bool,
    /// The thread that saved the recipe, which `vendor-apps save` notes. It
    /// leads the person back there, and proves nothing: any program of theirs
    /// can write the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// A group of the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Browsers,
    Chat,
    Work,
    Develop,
    Create,
    Services,
}

impl Group {
    /// Every group, in the order the catalog shows them.
    pub const ALL: [Self; 6] = [
        Self::Browsers,
        Self::Chat,
        Self::Work,
        Self::Develop,
        Self::Create,
        Self::Services,
    ];

    /// The group as a recipe's `app.group` spells it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Browsers => "browsers",
            Self::Chat => "chat",
            Self::Work => "work",
            Self::Develop => "develop",
            Self::Create => "create",
            Self::Services => "services",
        }
    }

    /// The group's heading.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Browsers => "Browsers",
            Self::Chat => "Chat",
            Self::Work => "Work",
            Self::Develop => "Develop",
            Self::Create => "Create",
            Self::Services => "Services",
        }
    }
}

/// The paragraphs of an `app.about`. A blank line parts two, and a single
/// line break is a space, so that a recipe's text may be wrapped.
pub fn paragraphs(about: &str) -> Vec<String> {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut within = false;
    for line in about.lines().map(str::trim) {
        match paragraphs.last_mut() {
            Some(paragraph) if within && !line.is_empty() => {
                paragraph.push(' ');
                paragraph.push_str(line);
            }
            _ if !line.is_empty() => paragraphs.push(line.to_string()),
            _ => {}
        }
        within = !line.is_empty();
    }
    paragraphs
}

impl App {
    /// The app of a recipe with no `[app]`, named for the recipe's file:
    /// `my-tool` is `My Tool`.
    pub fn named_for(file: &str) -> Self {
        let words: Vec<String> = file
            .split(['-', '_', '.'])
            .filter_map(|word| {
                let mut letters = word.chars();
                let first = letters.next()?;
                Some(first.to_uppercase().chain(letters).collect())
            })
            .collect();
        let name: String = words.join(" ").chars().take(MAX_NAME).collect();
        Self {
            name: name.trim_end().to_string(),
            group: None,
            maker: None,
            about: None,
            notes: Vec::new(),
            words: Vec::new(),
            homepage: None,
            plate: false,
            thread: None,
        }
    }

    pub(super) fn check(&self) -> Result<(), String> {
        check_app_name(&self.name)?;
        if let Some(maker) = &self.maker {
            check_line("app.maker", maker, MAX_NAME)?;
        }
        if let Some(about) = &self.about
            && (about.is_empty()
                || about.trim() != about
                || about.chars().count() > MAX_ABOUT
                || about.chars().any(|c| c != '\n' && misleads(c)))
        {
            return Err(format!(
                "`app.about` must be up to {MAX_ABOUT} characters of plain text, its paragraphs parted by a blank line, with no space or blank line at either end"
            ));
        }
        if self.notes.len() > MAX_NOTES {
            return Err(format!("`app.notes` has more than {MAX_NOTES} lines"));
        }
        for note in &self.notes {
            check_line("app.notes", note, MAX_NOTE)?;
        }
        if self.words.len() > MAX_WORDS {
            return Err(format!("`app.words` has more than {MAX_WORDS} words"));
        }
        if let Some(word) = self.words.iter().find(|word| !is_search_word(word)) {
            return Err(format!(
                "`app.words` names {word:?}: each is one lowercase word of {} to {} characters",
                WORD_LENGTH.start(),
                WORD_LENGTH.end()
            ));
        }
        if self
            .thread
            .as_deref()
            .is_some_and(|thread| !is_valid_thread_cgroup_name(thread))
        {
            return Err("`app.thread` is not a thread's ID".into());
        }
        if let Some(homepage) = &self.homepage {
            crate::apps::check_address(homepage).map_err(|e| format!("`app.homepage`: {e}"))?;
        }
        Ok(())
    }
}

/// Whether `app.name` may be `name`: one line of 1 to 40 characters that shows
/// a person all it holds.
pub fn check_app_name(name: &str) -> Result<(), String> {
    check_line("app.name", name, MAX_NAME)?;
    if name.contains('\\') {
        return Err("`app.name` must hold no `\\`".into());
    }
    Ok(())
}

fn is_search_word(word: &str) -> bool {
    WORD_LENGTH.contains(&word.chars().count())
        && !word.chars().any(|c| c == ' ' || misleads(c))
        && word.to_lowercase() == word
}

pub(super) fn check_description(description: &str) -> Result<(), String> {
    check_line("description", description, MAX_DESCRIPTION)
}

pub(super) fn check_line(key: &str, text: &str, most: usize) -> Result<(), String> {
    if text.is_empty() || text.trim() != text || text.chars().count() > most || text.chars().any(misleads) {
        return Err(format!(
            "`{key}` must be one line of 1 to {most} characters, with no space at either end, and no character that is drawn as nothing or as another space"
        ));
    }
    Ok(())
}
