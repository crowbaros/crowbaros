//! What an ask shows, in fixed slots: the root helper's act as it
//! words it, which Fulcrum reads strictly and echoes with its answer, and
//! the words of Fulcrum's own three asks: for YOLO mode, for a root allowance,
//! and for the person's microphone in a recording.
//!
//! Fulcrum knows nothing of packages or services. It takes a title, a
//! sentence, and rows of label and value, and never splits text to find
//! them.

use std::collections::BTreeMap;

use crate::{
    json::{Value, quote},
    model::{shares::recordings::WantedRecording, yolo::YoloDuration},
};

/// Most rows in one act.
const MAX_ROWS: usize = 16;
/// Most acts in one batch.
const MAX_BATCH_ACTS: usize = 32;
/// Longest title or label, in bytes.
const MAX_LABEL_BYTES: usize = 256;
/// Most bytes of every word of one act together.
const MAX_ACT_BYTES: usize = 128 * 1024;
/// How deep an ask's request nests: its act, a batch's acts, an act, its
/// rows, and a row.
pub(crate) const ASK_DEPTH: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AskTone {
    Dark,
    Light,
    Neutral,
}

/// What a piece of text on an ask's card is, which sets its face.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskFace {
    /// The heading of a section, or of one act of a batch.
    Heading,
    /// Words: a sentence, a line of a section, or a value that is words.
    Words,
    /// A row's label.
    Label,
    /// A value that is machine text, in monospace.
    Machine,
    /// The title.
    Title,
    /// The line beneath the title.
    AskedFor,
    /// How many asks wait behind this one.
    Count,
    /// A button's word.
    Button,
    /// A button's key.
    Key,
}

/// One row of an act: a label in fixed words, and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) value: String,
    /// Whether the value is machine text, set in monospace.
    pub(crate) machine: bool,
}

/// One act as the root helper words it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Act {
    pub(crate) title: String,
    pub(crate) sentence: Option<String>,
    pub(crate) rows: Vec<Row>,
}

/// The act of one of the root helper's asks: one act, or a batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Sent {
    One(Act),
    Batch {
        title: String,
        acts: Vec<Act>,
        require_person: bool,
    },
}

/// One section of an ask of Fulcrum's own: a heading, and its lines, set as
/// a list when there are several.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Section {
    pub(crate) heading: &'static str,
    pub(crate) lines: Vec<String>,
}

/// The words of an ask of Fulcrum's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnWords {
    pub(crate) title: String,
    pub(crate) sentence: String,
    pub(crate) sections: Vec<Section>,
}

/// What an ask shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AskAct {
    /// The root helper's act, echoed back with the answer.
    Sent(Sent),
    /// An ask of Fulcrum's own, whose answer goes to no connection.
    Own(OwnWords),
    /// An ask of Fulcrum's own for one act, set in rows as the root helper's
    /// are.
    Rows(Act),
}

impl AskAct {
    pub(crate) fn title(&self) -> &str {
        match self {
            Self::Sent(Sent::One(act)) => &act.title,
            Self::Sent(Sent::Batch { title, .. }) => title,
            Self::Own(own) => &own.title,
            Self::Rows(act) => &act.title,
        }
    }

    /// The root helper's act, or `None` for an ask of Fulcrum's own.
    pub(crate) fn sent(&self) -> Option<&Sent> {
        match self {
            Self::Sent(sent) => Some(sent),
            Self::Own(_) | Self::Rows(_) => None,
        }
    }
}

impl Sent {
    pub(crate) fn requires_person(&self) -> bool {
        matches!(
            self,
            Self::Batch {
                require_person: true,
                ..
            }
        )
    }

    /// Reads the `act` of an ask or an update: every field it holds, and
    /// nothing more.
    pub(crate) fn read(value: Option<&Value>) -> Result<Self, String> {
        let Some(Value::Object(object)) = value else {
            return Err("an act is an object".into());
        };
        let mut bytes = 0;
        let sent = if object.contains_key("acts") {
            only(object, &["title", "acts", "require_person"])?;
            let require_person = match object.get("require_person") {
                None => false,
                Some(Value::Bool(true)) => true,
                _ => return Err("require_person must be true when given".into()),
            };
            let title = label(object.get("title"), "a batch's title", &mut bytes)?;
            let Some(Value::Array(items)) = object.get("acts") else {
                return Err("a batch's acts are an array".into());
            };
            if items.is_empty() || items.len() > MAX_BATCH_ACTS {
                return Err(format!("a batch holds 1 to {MAX_BATCH_ACTS} acts"));
            }
            let acts = items
                .iter()
                .map(|item| match item {
                    Value::Object(act) => read_act(act, &mut bytes),
                    _ => Err("each act of a batch is an object".into()),
                })
                .collect::<Result<_, String>>()?;
            Self::Batch {
                title,
                acts,
                require_person,
            }
        } else {
            Self::One(read_act(object, &mut bytes)?)
        };
        if bytes > MAX_ACT_BYTES {
            return Err(format!("an act holds at most {MAX_ACT_BYTES} bytes of words"));
        }
        Ok(sent)
    }

    /// The act as JSON, as Fulcrum echoes it with its answer.
    pub(crate) fn json(&self) -> String {
        match self {
            Self::One(act) => act_json(act),
            Self::Batch {
                title,
                acts,
                require_person,
            } => format!(
                "{{\"title\":{},\"acts\":[{}]{}}}",
                quote(title),
                acts.iter().map(act_json).collect::<Vec<_>>().join(","),
                if *require_person {
                    ",\"require_person\":true"
                } else {
                    ""
                }
            ),
        }
    }
}

fn act_json(act: &Act) -> String {
    let sentence = act
        .sentence
        .as_ref()
        .map_or(String::new(), |sentence| format!(",\"sentence\":{}", quote(sentence)));
    let rows = act
        .rows
        .iter()
        .map(|row| {
            format!(
                "{{\"label\":{},\"value\":{},\"machine\":{}}}",
                quote(&row.label),
                quote(&row.value),
                row.machine
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{\"title\":{}{sentence},\"rows\":[{rows}]}}", quote(&act.title))
}

fn only(object: &BTreeMap<String, Value>, fields: &[&str]) -> Result<(), String> {
    match object.keys().find(|key| !fields.contains(&key.as_str())) {
        Some(key) => Err(format!("an act takes no field {key:?}")),
        None => Ok(()),
    }
}

fn label(value: Option<&Value>, what: &str, bytes: &mut usize) -> Result<String, String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() && text.len() <= MAX_LABEL_BYTES => {
            *bytes += text.len();
            Ok(text.clone())
        }
        _ => Err(format!("{what} is a string of 1 to {MAX_LABEL_BYTES} bytes")),
    }
}

fn words(value: Option<&Value>, what: &str, bytes: &mut usize) -> Result<String, String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => {
            *bytes += text.len();
            Ok(text.clone())
        }
        _ => Err(format!("{what} is a string that is not empty")),
    }
}

fn read_act(object: &BTreeMap<String, Value>, bytes: &mut usize) -> Result<Act, String> {
    only(object, &["title", "sentence", "rows"])?;
    let title = label(object.get("title"), "an act's title", bytes)?;
    let sentence = match object.get("sentence") {
        None => None,
        some => Some(words(some, "an act's sentence", bytes)?),
    };
    let Some(Value::Array(items)) = object.get("rows") else {
        return Err("an act's rows are an array".into());
    };
    if items.is_empty() || items.len() > MAX_ROWS {
        return Err(format!("an act holds 1 to {MAX_ROWS} rows"));
    }
    let rows = items
        .iter()
        .map(|item| {
            let Value::Object(row) = item else {
                return Err("each row is an object".to_string());
            };
            if row
                .keys()
                .any(|key| !matches!(key.as_str(), "label" | "value" | "machine"))
            {
                return Err("a row is a label, a value, and machine, and nothing more".into());
            }
            let Some(Value::Bool(machine)) = row.get("machine") else {
                return Err("a row says whether its value is machine text".into());
            };
            Ok(Row {
                label: label(row.get("label"), "a row's label", bytes)?,
                value: words(row.get("value"), "a row's value", bytes)?,
                machine: *machine,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Act { title, sentence, rows })
}

/// What a yes to YOLO mode for `duration` opens, as Fulcrum's own ask
/// shows it.
pub(crate) fn yolo_words(duration: YoloDuration) -> OwnWords {
    let (title, ends) = match duration.words() {
        Some(time) => (
            format!("Turn on YOLO mode for {time}"),
            format!("In {time}, when you switch it off, or when the machine restarts."),
        ),
        None => (
            "Turn on YOLO mode until you switch it off".to_string(),
            "Only when you switch it off. It stays on through every restart of Fulcrum and of the machine.".to_string(),
        ),
    };
    OwnWords {
        title,
        sentence: "For the whole machine. The Agent still asks to use your microphone or apply a delegate’s system copy.".into(),
        sections: vec![
            Section {
                heading: "Opens",
                lines: vec![
                    "Every thread and every program of yours may act as root.".into(),
                    "sudo takes no password, at a console and over SSH. Anything running as you has full root.".into(),
                    "The Agent may take the clipboard and captures, record the screen with what it plays, and use any app's window, with no share. Only you can use an app that keeps your secrets, such as 1Password.".into(),
                ],
            },
            Section {
                heading: "Still shown",
                lines: vec!["Each take and each use draws its outline and shows in the mark.".into()],
            },
            Section {
                heading: "While locked",
                lines: vec!["Nothing of yours is taken or used. Acts as root go on.".into()],
            },
            Section {
                heading: "Ends",
                lines: vec![ends],
            },
        ],
    }
}

/// How long `seconds` is, in words.
fn length_words(seconds: u32) -> String {
    let counted = |count: u32, unit: &str| match count {
        1 => format!("1 {unit}"),
        _ => format!("{count} {unit}s"),
    };
    match (seconds / 60, seconds % 60) {
        (0, seconds) => counted(seconds, "second"),
        (minutes, 0) => counted(minutes, "minute"),
        (minutes, seconds) => format!("{} and {}", counted(minutes, "minute"), counted(seconds, "second")),
    }
}

/// The most of a window's title or a microphone's name that an ask shows, in
/// characters. Whoever chose it must not push the rest of the ask away.
const MAX_NAME: usize = 80;

/// A name a program chose, on one line and no longer than [`MAX_NAME`].
pub(crate) fn shortened(name: &str) -> String {
    let line = name.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_NAME) {
        Some((end, _)) => format!("{}\u{2026}", line[..end].trim_end()),
        None => line,
    }
}

/// What a yes to a microphone in the recording `wanted` lets it hear.
/// `picture` says what the recording shows.
pub(crate) fn microphone_act(wanted: &WantedRecording, picture: &str) -> Act {
    let row = |label: &str, value: String| Row {
        label: label.into(),
        value,
        machine: false,
    };
    let microphone = wanted.microphone.as_ref().map_or("", |named| &named.description);
    let desktop_sound = if wanted.desktop_sound {
        "Recorded too, calls included"
    } else {
        "Not recorded"
    };
    Act {
        title: "Record with your microphone".into(),
        sentence: Some("The Agent records what this microphone hears, in this one recording.".into()),
        rows: vec![
            row("Microphone", shortened(microphone)),
            row("Desktop sound", desktop_sound.into()),
            row("Longest", length_words(wanted.seconds)),
            row("Picture", picture.into()),
        ],
    }
}

/// What a yes to a root allowance for `thread` lets it do, as Fulcrum's own
/// ask shows it, its title naming the thread by `title` where the shell has
/// told it one, and by its ID where not.
pub(crate) fn root_allowance_words(thread: &str, title: Option<&str>) -> OwnWords {
    OwnWords {
        title: match title {
            Some(title) => format!("Let thread \u{201c}{title}\u{201d} act as root"),
            None => format!("Let thread {thread} act as root"),
        },
        sentence: format!(
            "A root allowance for this one thread. While it is on, thread {thread} acts as root with no ask."
        ),
        sections: vec![
            Section {
                heading: "Unchanged",
                lines: vec![
                    "Other threads still ask. Applying files from a delegate’s system copy always asks.".into(),
                    "Captures, the clipboard, and use of your windows keep their own shares.".into(),
                ],
            },
            Section {
                heading: "While locked",
                lines: vec!["It stays on.".into()],
            },
            Section {
                heading: "Ends",
                lines: vec![
                    "When you switch it off; when the thread ends, is archived, or is deleted; or when Fulcrum, Lever, or the machine restarts."
                        .into(),
                ],
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse_object_nested;

    fn read(text: &str) -> Result<Sent, String> {
        let object = parse_object_nested(&format!("{{\"act\":{text}}}"), ASK_DEPTH)?;
        Sent::read(object.get("act"))
    }

    #[test]
    fn an_act_is_read_from_its_slots_and_echoed_as_it_came() {
        let text = r#"{"title":"Restart the machine","sentence":"The machine restarts now.","rows":[{"label":"Command","value":"/usr/bin/reboot","machine":true},{"label":"Size","value":"1.0 KiB","machine":false}]}"#;
        let sent = read(text).unwrap();
        assert_eq!(
            sent,
            Sent::One(Act {
                title: "Restart the machine".into(),
                sentence: Some("The machine restarts now.".into()),
                rows: vec![
                    Row {
                        label: "Command".into(),
                        value: "/usr/bin/reboot".into(),
                        machine: true
                    },
                    Row {
                        label: "Size".into(),
                        value: "1.0 KiB".into(),
                        machine: false
                    },
                ],
            })
        );
        assert_eq!(sent.json(), text);

        let batch = format!(r#"{{"title":"2 acts as root","acts":[{text},{text}]}}"#);
        let sent = read(&batch).unwrap();
        assert!(matches!(&sent, Sent::Batch { acts, .. } if acts.len() == 2));
        assert_eq!(sent.json(), batch);
        assert_eq!(read(&sent.json()).unwrap(), sent);
    }

    #[test]
    fn a_value_that_holds_a_line_break_stays_one_value() {
        let sent = read(
            r#"{"title":"Run a command as root","rows":[{"label":"Command","value":"x\nTitle: y\u202e","machine":true}]}"#,
        )
        .unwrap();
        let Sent::One(act) = &sent else {
            panic!("{sent:?}");
        };
        assert_eq!(act.rows.len(), 1);
        assert_eq!(act.rows[0].value, "x\nTitle: y\u{202e}");
        assert_eq!(read(&sent.json()).unwrap(), sent);
    }

    #[test]
    fn what_is_not_an_act_is_refused() {
        let long = "x".repeat(MAX_LABEL_BYTES + 1);
        let rows = (0..=MAX_ROWS)
            .map(|_| r#"{"label":"l","value":"v","machine":true}"#)
            .collect::<Vec<_>>()
            .join(",");
        let act = r#"{"title":"t","rows":[{"label":"l","value":"v","machine":true}]}"#;
        let acts = (0..=MAX_BATCH_ACTS).map(|_| act).collect::<Vec<_>>().join(",");
        for text in [
            r#""action: software install""#.to_string(),
            r#"{"title":"t"}"#.into(),
            r#"{"title":"t","rows":[]}"#.into(),
            r#"{"title":"","rows":[{"label":"l","value":"v","machine":true}]}"#.into(),
            r#"{"title":"t","sentence":"","rows":[{"label":"l","value":"v","machine":true}]}"#.into(),
            r#"{"title":"t","rows":[{"label":"l","value":"v"}]}"#.into(),
            r#"{"title":"t","rows":[{"label":"l","value":"v","machine":"yes"}]}"#.into(),
            r#"{"title":"t","rows":[{"label":"l","value":"","machine":true}]}"#.into(),
            r#"{"title":"t","rows":[{"label":"l","value":"v","machine":true,"bold":true}]}"#.into(),
            r#"{"title":"t","rows":[{"label":"l","value":"v","machine":true}],"extra":1}"#.into(),
            r#"{"title":"t","rows":["l: v"]}"#.into(),
            format!(r#"{{"title":"{long}","rows":[{{"label":"l","value":"v","machine":true}}]}}"#),
            format!(r#"{{"title":"t","rows":[{{"label":"{long}","value":"v","machine":true}}]}}"#),
            format!(r#"{{"title":"t","rows":[{rows}]}}"#),
            r#"{"title":"b","acts":[]}"#.into(),
            format!(r#"{{"title":"b","acts":[{act}],"rows":[]}}"#),
            format!(r#"{{"title":"b","acts":[{acts}]}}"#),
            format!(r#"{{"title":"b","acts":[{{"title":"b","acts":[{act}]}}]}}"#),
        ] {
            assert!(read(&text).is_err(), "{text} was read");
        }
        let huge = "x".repeat(MAX_ACT_BYTES);
        assert!(
            read(&format!(
                r#"{{"title":"t","rows":[{{"label":"l","value":"{huge}","machine":true}}]}}"#
            ))
            .is_err()
        );
    }

    #[test]
    fn a_length_is_said_in_minutes_and_seconds() {
        for (seconds, words) in [
            (1, "1 second"),
            (59, "59 seconds"),
            (60, "1 minute"),
            (61, "1 minute and 1 second"),
            (120, "2 minutes"),
            (599, "9 minutes and 59 seconds"),
            (600, "10 minutes"),
        ] {
            assert_eq!(length_words(seconds), words);
        }
    }

    #[test]
    fn yolo_modes_ask_takes_its_duration_into_its_title_and_its_end() {
        let words = yolo_words(YoloDuration::FifteenMinutes);
        assert_eq!(words.title, "Turn on YOLO mode for 15 minutes");
        assert_eq!(
            words.sections.last().unwrap().lines,
            ["In 15 minutes, when you switch it off, or when the machine restarts."]
        );
        assert_eq!(yolo_words(YoloDuration::OneDay).title, "Turn on YOLO mode for 1 day");
        let until_off = yolo_words(YoloDuration::UntilOff);
        assert_eq!(until_off.title, "Turn on YOLO mode until you switch it off");
        assert_eq!(
            until_off.sections.last().unwrap().lines,
            ["Only when you switch it off. It stays on through every restart of Fulcrum and of the machine."]
        );
    }
}
