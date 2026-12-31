// SPDX-License-Identifier: MIT
//! An act as its ask shows it: the words the root helper sends Fulcrum, and
//! Fulcrum draws in fixed slots and echoes with its answer.
//!
//! The root helper writes every word. Fulcrum knows nothing of packages or
//! services: it draws the title, the sentence under it, and each row's label
//! and value, and sets a value in monospace when the value is machine text.

use serde::{Deserialize, Serialize};

/// One row of an act: a label in fixed words and its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActRow {
    /// Fixed words, never text from a caller.
    pub label: String,
    /// What the act holds there.
    pub value: String,
    /// Whether the value is machine text, a command, a path, or a package or
    /// service name, set in monospace, or words, set in the sans face.
    pub machine: bool,
}

impl ActRow {
    /// A row whose value is machine text.
    pub fn machine(label: &str, value: impl Into<String>) -> Self {
        Self {
            label: label.to_string(),
            value: value.into(),
            machine: true,
        }
    }

    /// A row whose value is words.
    pub fn words(label: &str, value: impl Into<String>) -> Self {
        Self {
            label: label.to_string(),
            value: value.into(),
            machine: false,
        }
    }
}

/// One act: the title that names it, the sentence that says what it does,
/// when it has one, and its rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActWords {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    pub rows: Vec<ActRow>,
}

/// An ordered list of acts behind one ask, titled by its count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchWords {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_person: bool,
    pub title: String,
    pub acts: Vec<ActWords>,
}

/// The `act` of an ask: one act, or a batch of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AskAct {
    One(ActWords),
    Batch(BatchWords),
}

impl AskAct {
    pub fn requires_person(&self) -> bool {
        matches!(self, Self::Batch(batch) if batch.require_person)
    }

    /// A batch of `count` acts, shown as `parts` in order. Its title says how
    /// many acts there are, and how many parts where an act has more than one.
    pub fn batch(count: usize, parts: Vec<ActWords>) -> Self {
        let title = batch_title(count);
        Self::Batch(BatchWords {
            require_person: false,
            title: if parts.len() == count {
                title
            } else {
                format!("{title}, in {} parts", parts.len())
            },
            acts: parts,
        })
    }

    /// How many bytes its words hold together: every title, sentence,
    /// label, and value. Fulcrum bounds an act by this count.
    pub fn words_bytes(&self) -> usize {
        match self {
            Self::One(act) => act.words_bytes(),
            Self::Batch(batch) => batch.title.len() + batch.acts.iter().map(ActWords::words_bytes).sum::<usize>(),
        }
    }

    /// The act as lines of text, for a terminal: the title, the sentence,
    /// and each row as `Label: value`. A batch numbers its acts and sets
    /// each one's lines under its number.
    pub fn text(&self) -> String {
        match self {
            Self::One(act) => act.lines().join("\n"),
            Self::Batch(batch) => {
                let mut lines = vec![batch.title.clone()];
                for (number, act) in batch.acts.iter().enumerate() {
                    let mark = format!("{}. ", number + 1);
                    let indent = " ".repeat(mark.len());
                    for (index, line) in act.lines().into_iter().enumerate() {
                        let lead = if index == 0 { &mark } else { &indent };
                        lines.push(format!("{lead}{line}"));
                    }
                }
                lines.join("\n")
            }
        }
    }
}

impl ActWords {
    fn words_bytes(&self) -> usize {
        self.title.len()
            + self.sentence.as_ref().map_or(0, String::len)
            + self
                .rows
                .iter()
                .map(|row| row.label.len() + row.value.len())
                .sum::<usize>()
    }

    fn lines(&self) -> Vec<String> {
        let mut lines = vec![self.title.clone()];
        lines.extend(self.sentence.clone());
        lines.extend(self.rows.iter().map(|row| format!("{}: {}", row.label, row.value)));
        lines
    }
}

/// The title of a batch of `count` acts.
pub fn batch_title(count: usize) -> String {
    if count == 1 {
        "1 act as root".to_string()
    } else {
        format!("{count} acts as root")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn install() -> ActWords {
        ActWords {
            title: "Install software".into(),
            sentence: None,
            rows: vec![
                ActRow::machine("Packages", "tree"),
                ActRow::machine("Command", "/usr/bin/xbps-install -y -- tree"),
            ],
        }
    }

    fn restart() -> ActWords {
        ActWords {
            title: "Restart the machine".into(),
            sentence: Some("The machine restarts now, and apps close without saving.".into()),
            rows: vec![ActRow::machine("Command", "/usr/bin/reboot")],
        }
    }

    #[test]
    fn an_act_is_written_as_its_title_sentence_and_rows() {
        assert_eq!(
            serde_json::to_value(AskAct::One(restart())).unwrap(),
            json!({
                "title": "Restart the machine",
                "sentence": "The machine restarts now, and apps close without saving.",
                "rows": [{"label": "Command", "value": "/usr/bin/reboot", "machine": true}]
            })
        );
        assert_eq!(
            serde_json::to_value(AskAct::One(install())).unwrap(),
            json!({
                "title": "Install software",
                "rows": [
                    {"label": "Packages", "value": "tree", "machine": true},
                    {"label": "Command", "value": "/usr/bin/xbps-install -y -- tree", "machine": true}
                ]
            })
        );
    }

    #[test]
    fn a_batch_is_titled_by_its_count_and_carries_its_acts_in_order() {
        let batch = AskAct::batch(2, vec![install(), restart()]);
        let written = serde_json::to_value(&batch).unwrap();
        assert_eq!(written["title"], "2 acts as root");
        assert_eq!(written["acts"][0]["title"], "Install software");
        assert_eq!(written["acts"][1]["title"], "Restart the machine");
        assert_eq!(serde_json::from_value::<AskAct>(written).unwrap(), batch);
        assert_eq!(batch_title(1), "1 act as root");
        assert_eq!(batch_title(32), "32 acts as root");
        let AskAct::Batch(in_parts) = AskAct::batch(2, vec![install(), restart(), restart()]) else {
            unreachable!()
        };
        assert_eq!(in_parts.title, "2 acts as root, in 3 parts");
    }

    #[test]
    fn an_act_is_read_back_strictly() {
        for act in [AskAct::One(install()), AskAct::batch(2, vec![install(), restart()])] {
            let written = serde_json::to_vec(&act).unwrap();
            assert_eq!(serde_json::from_slice::<AskAct>(&written).unwrap(), act);
        }
        for bad in [
            json!("Install software"),
            json!({"title": "Install software"}),
            json!({"title": "Install software", "rows": [], "extra": 1}),
            json!({"title": "x", "rows": [{"label": "Command", "value": "true"}]}),
            json!({"title": "x", "rows": [{"label": "Command", "value": "true", "machine": "yes"}]}),
            json!({"title": "x", "rows": [{"label": "C", "value": "t", "machine": true, "bold": true}]}),
            json!({"title": "2 acts as root", "acts": [{"title": "x"}]}),
            json!({"title": "2 acts as root", "acts": [], "rows": []}),
        ] {
            assert!(serde_json::from_value::<AskAct>(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_acts_size_is_the_bytes_of_its_words_and_not_of_their_json() {
        let backslashes = ActWords {
            title: "Run a command as root".into(),
            sentence: None,
            rows: vec![ActRow::machine("Command", "\\".repeat(10))],
        };
        assert_eq!(AskAct::One(backslashes.clone()).words_bytes(), 21 + 7 + 10);
        assert!(serde_json::to_vec(&AskAct::One(backslashes)).unwrap().len() > 21 + 7 + 20);
        assert_eq!(
            AskAct::batch(2, vec![install(), restart()]).words_bytes(),
            "2 acts as root".len()
                + "Install software".len()
                + "Packages".len()
                + "tree".len()
                + "Command".len()
                + "/usr/bin/xbps-install -y -- tree".len()
                + "Restart the machine".len()
                + "The machine restarts now, and apps close without saving.".len()
                + "Command".len()
                + "/usr/bin/reboot".len()
        );
    }

    #[test]
    fn a_terminal_reads_the_act_as_lines() {
        assert_eq!(
            AskAct::One(install()).text(),
            "Install software\nPackages: tree\nCommand: /usr/bin/xbps-install -y -- tree"
        );
        assert_eq!(
            AskAct::batch(2, vec![install(), restart()]).text(),
            "2 acts as root\n\
1. Install software\n   Packages: tree\n   Command: /usr/bin/xbps-install -y -- tree\n\
2. Restart the machine\n   The machine restarts now, and apps close without saving.\n   Command: /usr/bin/reboot"
        );
    }
}
