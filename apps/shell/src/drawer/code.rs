// SPDX-License-Identifier: MIT
//! Code in an answer, coloured by its language.
//!
//! The grammars are syntect's, Sublime Text's own. What they say a part of
//! the code is (a comment, a string, a keyword) picks one of a few kinds, and
//! the drawer gives each kind a colour of the desktop theme. Code a Model
//! wrote is not trusted to be short or well formed: past the limits here, and
//! wherever a grammar gives up, the code shows plain.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, LazyLock, Mutex},
};

use syntect::{
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
    util::LinesWithEndings,
};

/// The most code that is coloured, and its longest line. More shows plain.
const MOST_BYTES: usize = 64 * 1024;
const MOST_LINES: usize = 2000;
const LONGEST_LINE: usize = 2000;
/// How many coloured blocks are kept. An answer that is still arriving makes
/// a new one with each piece, so the oldest go.
const KEPT: usize = 96;

/// What a part of the code is, as far as its colour goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Plain,
    Comment,
    String,
    /// A number, or a constant the language names, as `true`.
    Constant,
    Keyword,
    /// The name of a function or a command.
    Function,
    /// The name of a type.
    Type,
    /// A flag, or a variable.
    Variable,
}

/// One line of code as the parts to draw, each with its kind.
pub(crate) type Line = Vec<(String, Kind)>;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

/// The kinds, each with the scopes that mean it. The first that fits the
/// innermost scope wins, so the narrower come first.
static KINDS: LazyLock<Vec<(Scope, Kind)>> = LazyLock::new(|| {
    [
        ("comment", Kind::Comment),
        ("string", Kind::String),
        ("constant.character.escape", Kind::Constant),
        ("constant.numeric", Kind::Constant),
        ("constant.language", Kind::Constant),
        ("constant.other", Kind::Constant),
        ("keyword.operator", Kind::Plain),
        ("keyword", Kind::Keyword),
        ("storage", Kind::Keyword),
        ("entity.name.function", Kind::Function),
        ("support.function", Kind::Function),
        ("variable.function", Kind::Function),
        ("meta.function-call", Kind::Function),
        ("entity.name.type", Kind::Type),
        ("entity.name.class", Kind::Type),
        ("entity.name.tag", Kind::Keyword),
        ("entity.other.attribute-name", Kind::Variable),
        ("support.type", Kind::Type),
        ("support.class", Kind::Type),
        ("variable.parameter.option", Kind::Variable),
        ("variable.other", Kind::Variable),
        ("variable.language", Kind::Variable),
        ("punctuation", Kind::Plain),
    ]
    .into_iter()
    .filter_map(|(scope, kind)| Scope::new(scope).ok().map(|scope| (scope, kind)))
    .collect()
});

static KEPT_BLOCKS: LazyLock<Mutex<HashMap<u64, Arc<Vec<Line>>>>> = LazyLock::new(Default::default);

/// The kind of what the innermost scope that means anything says.
fn kind_of(stack: &ScopeStack) -> Kind {
    for scope in stack.as_slice().iter().rev() {
        if let Some((_, kind)) = KINDS.iter().find(|(prefix, _)| prefix.is_prefix_of(*scope)) {
            return *kind;
        }
    }
    Kind::Plain
}

/// Code as plain lines: what a language the drawer has no grammar for gets.
fn plain(text: &str) -> Vec<Line> {
    text.split('\n')
        .map(|line| vec![(line.to_string(), Kind::Plain)])
        .collect()
}

/// Colours `text` as the language a fence named. None where there is no
/// grammar for it, the code is past the limits, or the grammar gave up.
fn colour(language: &str, text: &str) -> Option<Vec<Line>> {
    if text.len() > MOST_BYTES || text.lines().count() > MOST_LINES || text.lines().any(|l| l.len() > LONGEST_LINE) {
        return None;
    }
    let syntax = SYNTAXES.find_syntax_by_token(language)?;
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut lines = Vec::new();
    for line in LinesWithEndings::from(text) {
        let ops = state.parse_line(line, &SYNTAXES).ok()?;
        let shown = line.trim_end_matches(['\n', '\r']);
        let mut parts: Line = Vec::new();
        let mut push = |from: usize, to: usize, kind: Kind| {
            let (from, to) = (from.min(shown.len()), to.min(shown.len()));
            if from >= to || !shown.is_char_boundary(from) || !shown.is_char_boundary(to) {
                return;
            }
            match parts.last_mut() {
                Some((text, last)) if *last == kind => text.push_str(&shown[from..to]),
                _ => parts.push((shown[from..to].to_string(), kind)),
            }
        };
        let mut at = 0;
        for (offset, op) in ops {
            push(at, offset, kind_of(&stack));
            stack.apply(&op).ok()?;
            at = at.max(offset);
        }
        push(at, shown.len(), kind_of(&stack));
        lines.push(parts);
    }
    Some(lines)
}

/// The lines of a block of code, each as its parts and their kinds. The
/// same code in the same language is coloured once.
pub(crate) fn lines(language: Option<&str>, text: &str) -> Arc<Vec<Line>> {
    let Some(language) = language.map(str::trim).filter(|l| !l.is_empty()) else {
        return Arc::new(plain(text));
    };
    let mut hasher = DefaultHasher::new();
    (language, text).hash(&mut hasher);
    let key = hasher.finish();
    if let Some(kept) = KEPT_BLOCKS.lock().ok().and_then(|kept| kept.get(&key).cloned()) {
        return kept;
    }
    let made = Arc::new(colour(language, text).unwrap_or_else(|| plain(text)));
    if let Ok(mut kept) = KEPT_BLOCKS.lock() {
        if kept.len() >= KEPT {
            kept.clear();
        }
        kept.insert(key, made.clone());
    }
    made
}

/// The name a block shows for its language: what its fence said, kept short.
pub(crate) fn language_label(language: Option<&str>) -> Option<String> {
    let language = language?.trim();
    (!language.is_empty()).then(|| language.chars().take(24).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(line: &Line) -> String {
        line.iter().map(|(text, _)| text.as_str()).collect()
    }

    fn kind_at(lines: &[Line], line: usize, needle: &str) -> Kind {
        lines[line]
            .iter()
            .find(|(text, _)| text.contains(needle))
            .map(|(_, kind)| *kind)
            .unwrap_or_else(|| panic!("{needle:?} is not a part of line {line}: {:?}", lines[line]))
    }

    #[test]
    fn a_shell_command_is_coloured_and_reads_back_as_it_was_written() {
        let code = "# set the default\nxdg-mime default 'chrome.desktop' \\\n  x-scheme-handler/https";
        let lines = lines(Some("sh"), code);
        let back: Vec<String> = lines.iter().map(joined).collect();
        assert_eq!(back.join("\n"), code, "colouring changed the code");
        assert_eq!(kind_at(&lines, 0, "set the default"), Kind::Comment);
        assert_eq!(kind_at(&lines, 1, "chrome.desktop"), Kind::String);
        assert_eq!(kind_at(&lines, 1, "xdg-mime"), Kind::Function);
    }

    #[test]
    fn rust_keywords_strings_and_numbers_have_their_kinds() {
        let lines = lines(
            Some("rust"),
            "fn main() {\n    let n = 42; // count\n    println!(\"hi\");\n}",
        );
        assert_eq!(kind_at(&lines, 0, "fn"), Kind::Keyword);
        assert_eq!(kind_at(&lines, 1, "42"), Kind::Constant);
        assert_eq!(kind_at(&lines, 1, "count"), Kind::Comment);
        assert_eq!(kind_at(&lines, 2, "hi"), Kind::String);
    }

    #[test]
    fn code_with_no_grammar_or_past_the_limits_shows_plain_and_whole() {
        for (language, code) in [
            (None, "a\n\nb".to_string()),
            (Some("no-such-language"), "a\n\nb".to_string()),
            (Some("sh"), "x".repeat(LONGEST_LINE + 1)),
            (Some("sh"), "echo\n".repeat(MOST_LINES + 1)),
        ] {
            let lines = lines(language, &code);
            assert!(
                lines.iter().flatten().all(|(_, kind)| *kind == Kind::Plain),
                "{language:?} was coloured"
            );
            let back: Vec<String> = lines.iter().map(joined).collect();
            assert_eq!(back.join("\n"), code);
        }
        assert_eq!(lines(Some("sh"), "").len(), 0);
    }

    #[test]
    fn the_same_code_is_coloured_once() {
        let first = lines(Some("json"), "{\"a\": 1}");
        let again = lines(Some("json"), "{\"a\": 1}");
        assert!(Arc::ptr_eq(&first, &again));
    }

    #[test]
    fn a_block_names_its_language_as_its_fence_did() {
        assert_eq!(language_label(Some("sh")).as_deref(), Some("sh"));
        assert_eq!(language_label(Some(" rust ")).as_deref(), Some("rust"));
        assert_eq!(language_label(Some(&"x".repeat(40))).map(|label| label.len()), Some(24));
        assert_eq!(language_label(Some("  ")), None);
        assert_eq!(language_label(None), None);
    }
}
