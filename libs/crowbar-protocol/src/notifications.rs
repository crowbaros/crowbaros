// SPDX-License-Identifier: MIT
//! The notification link between the person's notification service
//! (`base/notify`) and the shell (ADR 0041).
//!
//! The service runs as the person and connects to a socket the shell listens
//! on. Each end first states version 1 in a frame of its own
//! ([`crowbar_ipc::frames`]). Then the service sends [`ToShell`] frames, and the
//! shell answers with [`ToService`] frames when a card goes away, so the
//! service can tell the app why.
//!
//! The shell takes nothing on trust from this link: any program the person
//! runs could connect to it. So both ends bound and clean text with the same
//! functions here, and the shell clamps every timeout again.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Environment variable naming the link's socket. Base gives the shell the
/// path to listen at in it, and the shell has no link without it; the
/// service connects to the path it names in place of its own default.
pub const SOCKET_ENV: &str = "CROWBAR_NOTIFY_SOCKET";

/// The largest frame either end takes on the link.
pub const MAX_FRAME: usize = 16 * 1024;

/// The most characters of an app's name a card shows.
pub const MAX_APP_NAME: usize = 64;
/// The most characters of a summary a card shows.
pub const MAX_SUMMARY: usize = 160;
/// The most characters of a body a card shows.
pub const MAX_BODY: usize = 1024;

/// How long a card stays with nothing asked for.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a low-urgency card stays with nothing asked for.
pub const LOW_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest an app may ask a card to stay.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(30);
/// The shortest a card stays, so it can be read.
pub const MIN_TIMEOUT: Duration = Duration::from_secs(1);

/// How urgent an app says a notification is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    /// Stays until the person clicks it.
    Critical,
}

impl Urgency {
    /// Its name, as the link and logs give it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::Critical => "critical",
        }
    }

    /// The urgency the notification spec's `urgency` hint names: 0 low, 1
    /// normal, 2 critical. Anything else is normal.
    pub fn from_hint(value: Option<i64>) -> Self {
        match value {
            Some(0) => Self::Low,
            Some(2) => Self::Critical,
            _ => Self::Normal,
        }
    }
}

/// Why a card went away, as the notification spec numbers it for
/// `NotificationClosed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    /// Its time ran out.
    Expired,
    /// The person clicked it.
    Dismissed,
    /// The app asked with `CloseNotification`.
    Closed,
    /// Anything else: dropped while locked, pushed out by newer cards, or
    /// never drawn.
    Undefined,
}

impl CloseReason {
    /// The number the spec gives this reason.
    pub fn code(self) -> u32 {
        match self {
            Self::Expired => 1,
            Self::Dismissed => 2,
            Self::Closed => 3,
            Self::Undefined => 4,
        }
    }
}

/// What the service sends the shell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToShell {
    /// Show a card, or replace the one with the same `id`.
    Show {
        id: u32,
        app: String,
        summary: String,
        body: String,
        urgency: Urgency,
        /// How long the card stays, or `None` until it is clicked.
        timeout_ms: Option<u64>,
    },
    /// The app asked for this card to close.
    Close { id: u32 },
}

/// What the shell sends the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToService {
    /// A card went away, or was never drawn.
    Closed { id: u32, reason: CloseReason },
}

/// How long a card stays, from the urgency and the `expire_timeout` an app
/// gave `Notify`: `None` when it stays until clicked.
///
/// A critical card always stays. Otherwise -1, the spec's "as the server
/// likes", and 0, the spec's "never", both get the default for the urgency,
/// as only a critical card may stay. Any other time is held between one
/// second and [`MAX_TIMEOUT`].
pub fn timeout_for(urgency: Urgency, expire_timeout_ms: i64) -> Option<Duration> {
    match urgency {
        Urgency::Critical => None,
        _ if expire_timeout_ms <= 0 => Some(default_timeout(urgency)),
        _ => Some(Duration::from_millis(expire_timeout_ms as u64).clamp(MIN_TIMEOUT, MAX_TIMEOUT)),
    }
}

fn default_timeout(urgency: Urgency) -> Duration {
    if urgency == Urgency::Low {
        LOW_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    }
}

/// The shell's check of a timeout it was sent: a critical card stays, and
/// any other stays between one second and [`MAX_TIMEOUT`], never forever.
pub fn clamp_timeout(urgency: Urgency, timeout_ms: Option<u64>) -> Option<Duration> {
    match (urgency, timeout_ms) {
        (Urgency::Critical, _) => None,
        (_, None) => Some(default_timeout(urgency)),
        (_, Some(ms)) => Some(Duration::from_millis(ms).clamp(MIN_TIMEOUT, MAX_TIMEOUT)),
    }
}

/// Whether a character is one that changes how text around it reads without
/// showing itself: a control character, or a mark that reorders or hides
/// text. A notification never draws one.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// `text` as plain text a card can show: tabs become spaces, line breaks
/// are kept only if `lines` (at most one blank line in a row), every other
/// control or hidden character is removed, space at either end is trimmed,
/// and it is cut to `max` characters, ending in an ellipsis when cut.
pub fn clean_text(text: &str, max: usize, lines: bool) -> String {
    let mut out = String::new();
    let mut breaks = 0;
    for c in text.chars() {
        let c = match c {
            '\t' => ' ',
            '\r' => continue,
            '\n' if !lines => ' ',
            c => c,
        };
        if c == '\n' {
            breaks += 1;
            if breaks > 2 {
                continue;
            }
        } else if is_hidden(c) {
            continue;
        } else if c != ' ' {
            breaks = 0;
        }
        out.push(c);
    }
    let trimmed = out.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let mut cut: String = trimmed.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_critical_card_stays_and_others_last_their_default_or_what_was_asked_within_bounds() {
        let s = Duration::from_secs;
        assert_eq!(timeout_for(Urgency::Normal, -1), Some(s(8)));
        assert_eq!(timeout_for(Urgency::Low, -1), Some(s(5)));
        assert_eq!(timeout_for(Urgency::Critical, -1), None);
        assert_eq!(timeout_for(Urgency::Normal, 0), Some(s(8)));
        assert_eq!(timeout_for(Urgency::Low, 0), Some(s(5)));
        assert_eq!(timeout_for(Urgency::Critical, 0), None);
        assert_eq!(timeout_for(Urgency::Critical, 3000), None);
        assert_eq!(timeout_for(Urgency::Normal, 12_000), Some(s(12)));
        assert_eq!(timeout_for(Urgency::Normal, 600_000), Some(s(30)));
        assert_eq!(timeout_for(Urgency::Low, 10), Some(s(1)));
        assert_eq!(timeout_for(Urgency::Normal, i64::MIN), Some(s(8)));
    }

    #[test]
    fn the_shell_clamps_whatever_timeout_it_is_sent() {
        let s = Duration::from_secs;
        assert_eq!(clamp_timeout(Urgency::Critical, Some(1000)), None);
        assert_eq!(clamp_timeout(Urgency::Normal, None), Some(s(8)));
        assert_eq!(clamp_timeout(Urgency::Low, None), Some(s(5)));
        assert_eq!(clamp_timeout(Urgency::Normal, Some(u64::MAX)), Some(s(30)));
        assert_eq!(clamp_timeout(Urgency::Normal, Some(0)), Some(s(1)));
        assert_eq!(clamp_timeout(Urgency::Normal, Some(9000)), Some(s(9)));
    }

    #[test]
    fn urgency_comes_from_the_hint() {
        assert_eq!(Urgency::from_hint(Some(0)), Urgency::Low);
        assert_eq!(Urgency::from_hint(Some(1)), Urgency::Normal);
        assert_eq!(Urgency::from_hint(Some(2)), Urgency::Critical);
        assert_eq!(Urgency::from_hint(Some(7)), Urgency::Normal);
        assert_eq!(Urgency::from_hint(None), Urgency::Normal);
        for urgency in [Urgency::Low, Urgency::Normal, Urgency::Critical] {
            assert_eq!(serde_json::to_value(urgency).unwrap(), urgency.name());
        }
    }

    #[test]
    fn close_reasons_carry_the_specs_numbers() {
        let codes: Vec<u32> = [
            CloseReason::Expired,
            CloseReason::Dismissed,
            CloseReason::Closed,
            CloseReason::Undefined,
        ]
        .map(CloseReason::code)
        .to_vec();
        assert_eq!(codes, [1, 2, 3, 4]);
    }

    #[test]
    fn text_loses_controls_and_hidden_marks_and_is_cut_to_its_bound() {
        assert_eq!(
            clean_text("  Build\tdone \u{7}\u{1b}[31m ", 64, false),
            "Build done [31m"
        );
        assert_eq!(clean_text("one\r\ntwo\n\n\n\nthree", 64, true), "one\ntwo\n\nthree");
        assert_eq!(clean_text("one\ntwo", 64, false), "one two");
        assert_eq!(clean_text("pay\u{202E}gpj.exe", 64, false), "paygpj.exe");
        assert_eq!(clean_text("a\u{200B}b\u{FEFF}c\u{2066}d", 64, false), "abcd");
        assert_eq!(clean_text("abcdefghij", 5, false), "abcd…");
        assert_eq!(clean_text("abc  defghij", 5, false), "abc…");
        assert_eq!(clean_text("ééééé", 5, false), "ééééé");
        assert_eq!(clean_text("\u{0}\u{0}", 5, false), "");
        assert_eq!(
            clean_text(&"x".repeat(10_000), MAX_BODY, true).chars().count(),
            MAX_BODY
        );
    }

    #[test]
    fn the_link_speaks_tagged_json_and_refuses_what_it_does_not_know() {
        let show = ToShell::Show {
            id: 7,
            app: "Files".into(),
            summary: "Copied".into(),
            body: "3 files".into(),
            urgency: Urgency::Low,
            timeout_ms: Some(5000),
        };
        let value = serde_json::to_value(&show).unwrap();
        assert_eq!(
            value,
            json!({"op": "show", "id": 7, "app": "Files", "summary": "Copied", "body": "3 files",
                   "urgency": "low", "timeout_ms": 5000})
        );
        assert_eq!(serde_json::from_value::<ToShell>(value).unwrap(), show);
        assert_eq!(
            serde_json::to_value(ToService::Closed {
                id: 7,
                reason: CloseReason::Dismissed
            })
            .unwrap(),
            json!({"op": "closed", "id": 7, "reason": "dismissed"})
        );
        for bad in [
            json!({"op": "show", "id": 1, "app": "a", "summary": "s", "body": "b", "urgency": "low",
                   "timeout_ms": null, "actions": ["yes"]}),
            json!({"op": "ask", "id": 1}),
            json!({"op": "close"}),
            json!({"op": "show", "id": 1, "app": "a", "summary": "s", "body": "b", "urgency": "loud",
                   "timeout_ms": null}),
        ] {
            assert!(serde_json::from_value::<ToShell>(bad.clone()).is_err(), "{bad}");
        }
    }
}
