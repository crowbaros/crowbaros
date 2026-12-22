// SPDX-License-Identifier: MIT
//! What a thread's record keeps of a recording Lever had made for it.

use crate::recorder::{Ending, Heard};
use serde::{Deserialize, Serialize};

/// The kind of the act that stands for a recording in a thread. Lever alone
/// writes it, and never takes one from a harness.
pub const RECORDING_ACT: &str = "screen-recording";

/// The detail of a [`RECORDING_ACT`], as JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRecording {
    /// The window or display it is of, in words.
    pub what: String,
    /// When it began, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// The file it is to be, known from when it began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saves_to: Option<String>,
    /// Its file, once it is saved. There is none for one that was discarded or
    /// lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_ms: Option<u64>,
    /// Why it ended, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<Ending>,
    /// How each source did, or nothing for one that was not to be recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_sound: Option<Heard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<Heard>,
}

impl ThreadRecording {
    /// Its sound in a few words, which never name a source that was not heard,
    /// or nothing where that is not known.
    pub fn sound_words(&self) -> Option<&'static str> {
        self.length_ms?;
        let heard = |source: Option<Heard>| source.is_some_and(|heard| heard.heard_ms > 0 && !heard.silent);
        Some(match (heard(self.desktop_sound), heard(self.microphone)) {
            (true, true) => "desktop sound and microphone",
            (true, false) => "desktop sound",
            (false, true) => "microphone",
            (false, false) => "no sound",
        })
    }

    /// Its length as a clock shows it.
    pub fn length_words(&self) -> Option<String> {
        let seconds = self.length_ms? / 1000;
        Some(format!("{}:{:02}", seconds / 60, seconds % 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(heard_ms: u64, silent: bool, lost: bool) -> Option<Heard> {
        Some(Heard { heard_ms, silent, lost })
    }

    #[test]
    fn a_source_that_was_not_heard_is_never_named() {
        let of = |desktop_sound, microphone| {
            ThreadRecording {
                what: "Calculator".into(),
                since: None,
                saves_to: None,
                path: None,
                length_ms: Some(42_900),
                ending: None,
                desktop_sound,
                microphone,
            }
            .sound_words()
            .unwrap()
        };
        for missing in [
            None,
            heard(0, true, true),
            heard(0, false, true),
            heard(900, true, false),
        ] {
            assert_eq!(of(missing, missing), "no sound", "{missing:?}");
            assert_eq!(of(heard(900, false, false), missing), "desktop sound", "{missing:?}");
            assert_eq!(of(missing, heard(900, false, true)), "microphone", "{missing:?}");
        }
        assert_eq!(
            of(heard(900, false, false), heard(900, false, false)),
            "desktop sound and microphone"
        );
    }

    #[test]
    fn a_length_reads_as_a_clock() {
        for (length_ms, words) in [(0, "0:00"), (42_900, "0:42"), (60_000, "1:00"), (600_000, "10:00")] {
            let recording = ThreadRecording {
                what: "DP-1".into(),
                since: None,
                saves_to: None,
                path: None,
                length_ms: Some(length_ms),
                ending: None,
                desktop_sound: None,
                microphone: None,
            };
            assert_eq!(recording.length_words().as_deref(), Some(words));
        }
        let found = r#"{"what":"DP-1","path":"/t/recording.mp4"}"#;
        let found: ThreadRecording = serde_json::from_str(found).unwrap();
        assert_eq!((found.length_words(), found.sound_words()), (None, None));
    }
}
