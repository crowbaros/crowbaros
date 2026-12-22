// SPDX-License-Identifier: MIT
//! The notification link between the person's notification service
//! (`base/notify`) and the shell.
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

/// The notification service's well-known name and interface on the person's
/// session bus.
pub const BUS_NAME: &str = "org.freedesktop.Notifications";
/// The object the notification service serves on the session bus.
pub const OBJECT_PATH: &str = "/org/freedesktop/Notifications";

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
/// The most buttons a card has.
pub const MAX_ACTIONS: usize = 2;
/// The most characters of a button's label a card shows.
pub const MAX_ACTION_LABEL: usize = 24;
/// The longest key an app may give a button, in bytes.
pub const MAX_ACTION_KEY: usize = 64;
/// The key the notification spec gives a click on the card itself, which is
/// no button.
pub const DEFAULT_ACTION: &str = "default";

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

/// A button on a card. Pressing it takes the card down and tells the app its
/// key, and does nothing else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardAction {
    /// What the app calls it, given back when it is pressed.
    pub key: String,
    pub label: String,
}

/// The buttons a card shows for `actions`, the keys and labels an app or the
/// service gave: at most [`MAX_ACTIONS`], each with a key of up to
/// [`MAX_ACTION_KEY`] bytes that is not [`DEFAULT_ACTION`] and a label that is
/// not empty once cleaned.
pub fn card_actions<'a>(actions: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<CardAction> {
    actions
        .into_iter()
        .filter(|(key, _)| !key.is_empty() && key.len() <= MAX_ACTION_KEY && *key != DEFAULT_ACTION)
        .map(|(key, label)| CardAction {
            key: key.to_owned(),
            label: clean_text(label, MAX_ACTION_LABEL, false),
        })
        .filter(|action| !action.label.is_empty())
        .take(MAX_ACTIONS)
        .collect()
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
        /// The card's buttons, in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        actions: Vec<CardAction>,
    },
    /// The app asked for this card to close.
    Close { id: u32 },
}

/// What the shell sends the service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToService {
    /// The person pressed the button with this key. `Closed` follows.
    Pressed { id: u32, key: String },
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
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn timeout_examples_show_defaults_clamping_and_critical_behavior() {
        let s = Duration::from_secs;
        assert_eq!(timeout_for(Urgency::Normal, -1), Some(s(8)));
        assert_eq!(timeout_for(Urgency::Low, -1), Some(s(5)));
        assert_eq!(timeout_for(Urgency::Critical, 3000), None);
        assert_eq!(timeout_for(Urgency::Normal, 12_000), Some(s(12)));
        assert_eq!(clamp_timeout(Urgency::Normal, None), Some(s(8)));
        assert_eq!(clamp_timeout(Urgency::Normal, Some(0)), Some(s(1)));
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

    proptest! {
        #[test]
        fn a_card_has_few_buttons_each_with_a_bounded_key_and_a_label(
            given in prop::collection::vec((".{0,80}", "\\PC{0,60}"), 0..6),
        ) {
            let actions = card_actions(given.iter().map(|(key, label)| (key.as_str(), label.as_str())));
            prop_assert!(actions.len() <= MAX_ACTIONS);
            for action in &actions {
                prop_assert!(!action.key.is_empty() && action.key.len() <= MAX_ACTION_KEY);
                prop_assert!(!action.label.is_empty() && action.label.chars().count() <= MAX_ACTION_LABEL);
                prop_assert!(given.iter().any(|(key, _)| *key == action.key));
            }
            let again = card_actions(actions.iter().map(|a| (a.key.as_str(), a.label.as_str())));
            prop_assert_eq!(again, actions);
        }
    }

    #[test]
    fn a_click_on_the_card_itself_is_no_button() {
        let actions = card_actions([
            (DEFAULT_ACTION, "Open"),
            ("a", "\u{7}"),
            ("b", "Switch"),
            ("c", "Keep"),
            ("d", "More"),
        ]);
        let keys: Vec<&str> = actions.iter().map(|action| action.key.as_str()).collect();
        assert_eq!(keys, ["b", "c"]);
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
            actions: Vec::new(),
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
        let with_buttons = json!({"op": "show", "id": 7, "app": "Files", "summary": "Copied", "body": "",
                                  "urgency": "low", "timeout_ms": 5000,
                                  "actions": [{"key": "open", "label": "Open"}]});
        let shown: ToShell = serde_json::from_value(with_buttons.clone()).unwrap();
        assert_eq!(serde_json::to_value(&shown).unwrap(), with_buttons);
        assert_eq!(
            serde_json::to_value(ToService::Pressed {
                id: 7,
                key: "open".into()
            })
            .unwrap(),
            json!({"op": "pressed", "id": 7, "key": "open"})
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

#[cfg(kani)]
mod proofs {
    use super::*;

    impl kani::Arbitrary for Urgency {
        fn any() -> Self {
            let value = match kani::any::<u8>() {
                0 => Self::Low,
                1 => Self::Normal,
                _ => Self::Critical,
            };
            match value {
                Self::Low | Self::Normal | Self::Critical => value,
            }
        }
    }

    fn any_noncritical_urgency() -> Urgency {
        if kani::any() { Urgency::Low } else { Urgency::Normal }
    }

    /// Contract: Critical notifications never receive an automatic timeout from
    /// either the notification service (`timeout_for`) or the shell (`clamp_timeout`).
    /// Domain: Every representable `i64` (`i64::MIN..=i64::MAX`) and `Option<u64>`.
    /// Assumptions / bounds: None; straight-line integer arithmetic over the full domain.
    #[kani::proof]
    fn critical_notifications_never_timeout() {
        let expire_timeout_ms: i64 = kani::any();
        let wire_timeout_ms: Option<u64> = kani::any();

        assert_eq!(timeout_for(Urgency::Critical, expire_timeout_ms), None);
        assert_eq!(clamp_timeout(Urgency::Critical, wire_timeout_ms), None);
    }

    /// Contract: Every noncritical notification gets an automatic timeout from
    /// `timeout_for` between 1 and 30 seconds inclusive, with whole milliseconds
    /// representable in `u64` and no panic or overflow.
    /// Domain: `urgency` in `{Low, Normal}`, `expire_timeout_ms` in `i64::MIN..=i64::MAX`.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn noncritical_service_timeout_is_always_bounded() {
        let urgency = any_noncritical_urgency();
        let expire_timeout_ms: i64 = kani::any();

        let Some(duration) = timeout_for(urgency, expire_timeout_ms) else {
            panic!("noncritical notifications must receive a timeout");
        };
        assert!(duration >= Duration::from_secs(1));
        assert!(duration <= Duration::from_secs(30));
        assert_eq!(duration.subsec_nanos() % 1_000_000, 0);
        assert!(u64::try_from(duration.as_millis()).is_ok());
    }

    /// Contract: Every noncritical notification gets an automatic timeout from
    /// `clamp_timeout` between 1 and 30 seconds inclusive, with no panic or overflow.
    /// Domain: `urgency` in `{Low, Normal}`, `timeout_ms` in `{None} U {Some(0..=u64::MAX)}`.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn noncritical_shell_timeout_is_always_bounded() {
        let urgency = any_noncritical_urgency();
        let timeout_ms: Option<u64> = kani::any();

        let Some(duration) = clamp_timeout(urgency, timeout_ms) else {
            panic!("noncritical notifications must receive a timeout");
        };
        assert!(duration >= Duration::from_secs(1));
        assert!(duration <= Duration::from_secs(30));
        assert_eq!(duration.subsec_nanos() % 1_000_000, 0);
        assert!(u64::try_from(duration.as_millis()).is_ok());
    }

    /// Contract: At the D-Bus interface (`timeout_for`), any nonpositive request
    /// (`<= 0`, covering `-1` server-default, `0` never-expire, and negative values
    /// down to `i64::MIN`) resolves to the urgency default: 5s for Low, 8s for Normal.
    /// At the shell interface (`clamp_timeout`), `None` resolves to those same defaults,
    /// whereas `Some(0)` is an explicit zero-millisecond duration clamped up to 1s.
    /// Domain: `expire_timeout_ms` in `i64::MIN..=0`; `None` and `Some(0)` for `clamp_timeout`.
    /// Assumptions / bounds: Branching on `expire_timeout_ms <= 0` covers all nonpositive `i64`
    /// without vacuous assumptions.
    #[kani::proof]
    fn defaults_and_zero_distinction_across_interfaces() {
        let expire_timeout_ms: i64 = kani::any();
        if expire_timeout_ms <= 0 {
            assert_eq!(
                timeout_for(Urgency::Low, expire_timeout_ms),
                Some(Duration::from_secs(5))
            );
            assert_eq!(
                timeout_for(Urgency::Normal, expire_timeout_ms),
                Some(Duration::from_secs(8))
            );
        }

        assert_eq!(clamp_timeout(Urgency::Low, None), Some(Duration::from_secs(5)));
        assert_eq!(clamp_timeout(Urgency::Normal, None), Some(Duration::from_secs(8)));
        assert_eq!(clamp_timeout(Urgency::Low, Some(0)), Some(Duration::from_secs(1)));
        assert_eq!(clamp_timeout(Urgency::Normal, Some(0)), Some(Duration::from_secs(1)));
    }

    /// Contract: For noncritical notifications with an explicit positive duration in
    /// `timeout_for`, durations in `1_000..=30_000` ms are preserved verbatim, shorter
    /// positive durations clamp up to 1s, and longer durations clamp down to 30s.
    /// Domain: `urgency` in `{Low, Normal}`, `expire_timeout_ms` in `1..=i64::MAX`.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn service_explicit_durations_are_preserved_or_clamped() {
        let urgency = any_noncritical_urgency();
        let expire_timeout_ms: i64 = kani::any();
        if expire_timeout_ms > 0 {
            let expected = if expire_timeout_ms < 1_000 {
                Duration::from_secs(1)
            } else if expire_timeout_ms <= 30_000 {
                Duration::from_millis(expire_timeout_ms as u64)
            } else {
                Duration::from_secs(30)
            };
            assert_eq!(timeout_for(urgency, expire_timeout_ms), Some(expected));
        }
    }

    /// Contract: For noncritical notifications with `Some(ms)` in `clamp_timeout`,
    /// durations in `1_000..=30_000` ms are preserved verbatim, shorter durations
    /// (including `Some(0)`) clamp up to 1s, and longer durations clamp down to 30s.
    /// Domain: `urgency` in `{Low, Normal}`, `wire_ms` in `0..=u64::MAX`.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn shell_explicit_durations_are_preserved_or_clamped() {
        let urgency = any_noncritical_urgency();
        let wire_ms: u64 = kani::any();
        let expected = if wire_ms < 1_000 {
            Duration::from_secs(1)
        } else if wire_ms <= 30_000 {
            Duration::from_millis(wire_ms)
        } else {
            Duration::from_secs(30)
        };
        assert_eq!(clamp_timeout(urgency, Some(wire_ms)), Some(expected));
    }

    /// Contract: The shell (`clamp_timeout`) preserves every timeout produced by the
    /// notification service (`timeout_for`) after its millisecond `Option<u64>` wire
    /// encoding, for every urgency and every representable `i64` duration.
    /// Domain: Full `Urgency` x `i64` (`i64::MIN..=i64::MAX`).
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn shell_preserves_every_service_timeout() {
        let urgency: Urgency = kani::any();
        let expire_timeout_ms: i64 = kani::any();

        let from_service = timeout_for(urgency, expire_timeout_ms);
        let on_wire = from_service.map(|duration| {
            let Ok(ms) = u64::try_from(duration.as_millis()) else {
                panic!("service timeout milliseconds must fit in u64");
            };
            ms
        });
        assert_eq!(clamp_timeout(urgency, on_wire), from_service);
    }

    /// Contract: Re-clamping the wire millisecond encoding of `clamp_timeout`'s output
    /// produces the identical timeout (idempotence).
    /// Domain: Full `Urgency` x `Option<u64>`.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn clamp_timeout_is_idempotent() {
        let urgency: Urgency = kani::any();
        let timeout_ms: Option<u64> = kani::any();

        let first = clamp_timeout(urgency, timeout_ms);
        let reencoded = first.map(|duration| {
            let Ok(ms) = u64::try_from(duration.as_millis()) else {
                panic!("clamped timeout milliseconds must fit in u64");
            };
            ms
        });
        assert_eq!(clamp_timeout(urgency, reencoded), first);
    }
}
