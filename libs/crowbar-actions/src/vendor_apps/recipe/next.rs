use serde::{Deserialize, Serialize};

use super::app::check_line;
use super::validate::check_name;
use crate::apps::check_address;

const MAX_LABEL: usize = 24;
const MAX_SAYS: usize = 120;
const MAX_WORDS: usize = 16;
const MAX_LINES: usize = 4;
const MAX_LINE: usize = 120;
const NEVER_IN_A_LINK: [char; 6] = ['"', '`', '<', '>', '\\', '\u{7f}'];
const ENDS_A_SENTENCE: [char; 8] = ['.', ',', ':', ';', '!', '?', ')', '\''];

/// The step that is left to the person once an app is installed, such as
/// signing in: the `[next]` table of its recipe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Next {
    /// What its button says, such as `Sign in`.
    pub label: String,
    /// One line that says what is left and why.
    pub says: String,
    /// A command of the app's that exits 0 once the step is done.
    pub done: Vec<String>,
    /// Lines, each whole, that `done` prints when the step is done and it fails
    /// for another reason, such as an app that is signed in and turned off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub done_says: Vec<String>,
    /// The command of the app's that begins the step. It prints the address to
    /// open.
    pub run: Vec<String>,
    /// What the address begins with: a site's `https` address up to a `/`.
    pub link: String,
}

impl Next {
    pub(super) fn check(&self, is_a_program_of_it: impl Fn(&str) -> bool) -> Result<(), String> {
        check_line("next.label", &self.label, MAX_LABEL)?;
        check_line("next.says", &self.says, MAX_SAYS)?;
        for (key, command) in [("done", &self.done), ("run", &self.run)] {
            let Some(program) = command.first() else {
                return Err(format!("`next.{key}` names no program"));
            };
            check_name(program).map_err(|e| format!("`next.{key}`: {e}"))?;
            if !is_a_program_of_it(program) {
                return Err(format!(
                    "`next.{key}` starts with `{program}`, which is not one of the programs in `links`"
                ));
            }
            if command.len() > MAX_WORDS || command.iter().any(|word| word.chars().any(char::is_control)) {
                return Err(format!(
                    "`next.{key}` must be up to {MAX_WORDS} words with no control character"
                ));
            }
        }
        if self.done_says.len() > MAX_LINES {
            return Err(format!("`next.done_says` has more than {MAX_LINES} lines"));
        }
        for line in &self.done_says {
            check_line("next.done_says", line, MAX_LINE)?;
        }
        check_address(&self.link).map_err(|e| format!("`next.link`: {e}"))?;
        if !self.link.ends_with('/') {
            return Err(format!("`next.link` must end in `/`, and {:?} does not", self.link));
        }
        Ok(())
    }

    /// Whether the step is done, by how `done` ended and what it printed.
    pub fn is_done(&self, succeeded: bool, said: &str) -> bool {
        succeeded
            || said
                .lines()
                .any(|line| self.done_says.iter().any(|done| done == line.trim()))
    }

    /// The address `run` printed, in the text it gave so far. It says more than
    /// `link`, and one that a colon follows is what an error is about. One at the
    /// very end of the text counts only when that is `all` it says, since the
    /// rest of it may still come.
    pub fn address_in(&self, text: &str, all: bool) -> Option<String> {
        text.match_indices(&self.link).find_map(|(at, _)| {
            let rest = &text[at..];
            let ends = |c: char| c.is_whitespace() || c.is_control() || NEVER_IN_A_LINK.contains(&c);
            let end = rest.find(ends).or_else(|| all.then_some(rest.len()))?;
            let address = rest[..end].trim_end_matches(ENDS_A_SENTENCE);
            let after = rest[address.len()..].trim_start_matches(NEVER_IN_A_LINK);
            let is_one = address.len() > self.link.len() && !after.starts_with(':') && check_address(address).is_ok();
            is_one.then(|| address.to_string())
        })
    }
}
