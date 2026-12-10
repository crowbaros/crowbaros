use std::time::{SystemTime, UNIX_EPOCH};

use crate::event_loop::TimerId;

/// How long the person turns YOLO mode on for (ADR 0073).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum YoloDuration {
    FifteenMinutes,
    OneHour,
    OneDay,
    UntilOff,
}

impl YoloDuration {
    /// The duration the shell names, as `ask_yolo_mode` carries it.
    pub(crate) fn named(name: &str) -> Option<Self> {
        match name {
            "15-minutes" => Some(Self::FifteenMinutes),
            "1-hour" => Some(Self::OneHour),
            "1-day" => Some(Self::OneDay),
            "until-off" => Some(Self::UntilOff),
            _ => None,
        }
    }

    /// How many seconds it lasts, or `None` until it is turned off.
    pub(crate) fn seconds(self) -> Option<i64> {
        match self {
            Self::FifteenMinutes => Some(15 * 60),
            Self::OneHour => Some(60 * 60),
            Self::OneDay => Some(24 * 60 * 60),
            Self::UntilOff => None,
        }
    }

    /// How long it lasts, as the ask words it.
    pub(crate) fn words(self) -> Option<&'static str> {
        match self {
            Self::FifteenMinutes => Some("15 minutes"),
            Self::OneHour => Some("1 hour"),
            Self::OneDay => Some("1 day"),
            Self::UntilOff => None,
        }
    }
}

/// YOLO mode as it stands, or as its record says: off, or on until a Unix
/// time in seconds, or on until it is turned off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Yolo {
    #[default]
    Off,
    On {
        until: Option<i64>,
    },
}

impl Yolo {
    /// What it comes to at `now`: on with a deadline that has come is off.
    pub(crate) fn at(self, now: i64) -> Self {
        match self {
            Self::On { until: Some(until) } if until <= now => Self::Off,
            other => other,
        }
    }

    pub(crate) fn is_on(self) -> bool {
        matches!(self, Self::On { .. })
    }

    /// The deadline of a timed YOLO mode.
    pub(crate) fn until(self) -> Option<i64> {
        match self {
            Self::On { until } => until,
            Self::Off => None,
        }
    }

    /// The `yolo` event that asks the root helper to record it.
    pub(crate) fn event(self) -> String {
        match self {
            Self::Off => r#"{"event":"yolo","state":"off"}"#.to_string(),
            Self::On { until: None } => r#"{"event":"yolo","state":"on"}"#.to_string(),
            Self::On { until: Some(until) } => format!(r#"{{"event":"yolo","state":"on","until":{until}}}"#),
        }
    }
}

/// What Fulcrum does with a record the root helper sent.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Recorded {
    /// YOLO mode is now what the record says.
    Adopted,
    /// The record answers a word of Fulcrum's, or one the keeper is still
    /// to answer: nothing changes.
    Kept,
    /// The keeper answered the last word it was sent with a record that
    /// says otherwise: it could not record the word, and YOLO mode is now
    /// what the record says.
    Refused,
    /// Fulcrum holds a word given while no keeper had it, and the keeper is
    /// to be told to record it.
    Tell(Yolo),
}

/// YOLO mode, the root helper's connection that keeps its record, and the
/// words of the person's, or of its deadline, the keeper has yet to answer
/// (ADR 0073).
#[derive(Default)]
pub(crate) struct YoloMode {
    state: Yolo,
    keeper: Option<u64>,
    /// How many `yolo` events the keeper was sent and has not answered. The
    /// keeper answers each with one record, in order.
    unanswered: u32,
    /// A word was given that no keeper has answered, and the next keeper is
    /// to be told it instead of having its first record taken.
    for_the_next_keeper: bool,
    deadline_timer: Option<TimerId>,
    fixed_clock: Option<i64>,
}

impl YoloMode {
    /// The wall clock, in Unix seconds.
    pub(crate) fn now(&self) -> i64 {
        self.fixed_clock.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        })
    }

    /// Holds the wall clock at `now`, or lets it run with `None`.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn fix_clock(&mut self, now: Option<i64>) {
        self.fixed_clock = now;
    }

    /// YOLO mode as it is now, with a deadline that has come counted off.
    pub(crate) fn current(&self) -> Yolo {
        self.state.at(self.now())
    }

    /// YOLO mode as last set, a deadline that has come or not.
    pub(crate) fn held(&self) -> Yolo {
        self.state
    }

    pub(crate) fn is_on(&self) -> bool {
        self.current().is_on()
    }

    /// The person's word, or the deadline's: YOLO mode is `to`, and the
    /// keeper, if one is connected, is to record it. `None` when it is
    /// already `to`.
    pub(crate) fn word(&mut self, to: Yolo) -> Option<Option<u64>> {
        if self.state == to {
            return None;
        }
        self.state = to;
        match self.keeper {
            Some(_) => self.unanswered = self.unanswered.saturating_add(1),
            None => self.for_the_next_keeper = true,
        }
        Some(self.keeper)
    }

    /// The root helper's connection `conn` says what the record holds, and
    /// keeps it from now on.
    pub(crate) fn recorded(&mut self, conn: u64, record: Yolo) -> Recorded {
        let now = self.now();
        let record = record.at(now);
        let held = self.state.at(now);
        if self.keeper != Some(conn) {
            self.keeper_went();
            self.keeper = Some(conn);
            if self.for_the_next_keeper && record != held {
                self.unanswered = 1;
                return Recorded::Tell(held);
            }
            self.for_the_next_keeper = false;
            self.state = record;
            return Recorded::Adopted;
        }
        match self.unanswered {
            0 => {
                self.state = record;
                Recorded::Adopted
            }
            1 => {
                self.unanswered = 0;
                self.for_the_next_keeper = false;
                self.state = record;
                if record == held {
                    Recorded::Kept
                } else {
                    Recorded::Refused
                }
            }
            _ => {
                self.unanswered -= 1;
                Recorded::Kept
            }
        }
    }

    /// The root helper's connection `conn` went.
    pub(crate) fn connection_gone(&mut self, conn: u64) {
        if self.keeper == Some(conn) {
            self.keeper_went();
        }
    }

    /// The keeper went, or another took its place: a word it had not
    /// answered goes to the next keeper.
    fn keeper_went(&mut self) {
        if self.unanswered > 0 {
            self.for_the_next_keeper = true;
        }
        self.unanswered = 0;
        self.keeper = None;
    }

    pub(crate) fn deadline_timer(&self) -> Option<TimerId> {
        self.deadline_timer
    }

    pub(crate) fn take_deadline_timer(&mut self) -> Option<TimerId> {
        self.deadline_timer.take()
    }

    pub(crate) fn set_deadline_timer(&mut self, timer: TimerId) {
        self.deadline_timer = Some(timer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn at_now() -> YoloMode {
        let mut yolo = YoloMode::default();
        yolo.fix_clock(Some(NOW));
        yolo
    }

    #[test]
    fn a_deadline_that_has_come_is_off() {
        assert_eq!(Yolo::On { until: Some(NOW) }.at(NOW), Yolo::Off);
        assert_eq!(
            Yolo::On { until: Some(NOW + 1) }.at(NOW),
            Yolo::On { until: Some(NOW + 1) }
        );
        assert_eq!(Yolo::On { until: None }.at(NOW), Yolo::On { until: None });
    }

    #[test]
    fn a_record_is_adopted_while_fulcrum_holds_no_word_of_its_own() {
        let mut yolo = at_now();
        assert_eq!(yolo.recorded(1, Yolo::On { until: Some(NOW + 60) }), Recorded::Adopted);
        assert_eq!(yolo.current(), Yolo::On { until: Some(NOW + 60) });
        assert_eq!(yolo.recorded(1, Yolo::On { until: Some(NOW - 1) }), Recorded::Adopted);
        assert_eq!(yolo.current(), Yolo::Off);
    }

    #[test]
    fn a_word_given_with_no_keeper_is_told_to_the_next_until_it_is_answered() {
        let mut yolo = at_now();
        assert_eq!(yolo.word(Yolo::On { until: None }), Some(None));
        assert_eq!(yolo.recorded(1, Yolo::Off), Recorded::Tell(Yolo::On { until: None }));
        assert!(yolo.is_on());
        yolo.connection_gone(1);
        assert_eq!(yolo.recorded(2, Yolo::Off), Recorded::Tell(Yolo::On { until: None }));
        assert_eq!(yolo.recorded(2, Yolo::On { until: None }), Recorded::Kept);
        assert_eq!(yolo.recorded(2, Yolo::Off), Recorded::Adopted);
        assert!(!yolo.is_on());
        yolo.connection_gone(2);
        assert_eq!(yolo.recorded(3, Yolo::On { until: None }), Recorded::Adopted);
        assert!(yolo.is_on());
    }

    #[test]
    fn the_answer_to_the_last_word_is_the_record_and_earlier_answers_change_nothing() {
        let mut yolo = at_now();
        assert_eq!(yolo.recorded(1, Yolo::On { until: None }), Recorded::Adopted);
        assert_eq!(yolo.word(Yolo::Off), Some(Some(1)));
        assert_eq!(yolo.recorded(1, Yolo::On { until: None }), Recorded::Refused);
        assert!(yolo.is_on());

        assert_eq!(yolo.word(Yolo::Off), Some(Some(1)));
        assert_eq!(yolo.word(Yolo::On { until: None }), Some(Some(1)));
        assert_eq!(yolo.word(Yolo::Off), Some(Some(1)));
        assert_eq!(yolo.recorded(1, Yolo::Off), Recorded::Kept);
        assert_eq!(yolo.recorded(1, Yolo::On { until: None }), Recorded::Kept);
        assert!(!yolo.is_on());
        assert_eq!(yolo.recorded(1, Yolo::Off), Recorded::Kept);
        assert!(!yolo.is_on());
        assert_eq!(yolo.recorded(1, Yolo::On { until: None }), Recorded::Adopted);
        assert!(yolo.is_on());
    }

    #[test]
    fn a_word_the_keeper_went_without_answering_goes_to_the_next_keeper() {
        let mut yolo = at_now();
        assert_eq!(yolo.recorded(1, Yolo::Off), Recorded::Adopted);
        assert_eq!(yolo.word(Yolo::On { until: None }), Some(Some(1)));
        yolo.connection_gone(1);
        assert_eq!(yolo.recorded(2, Yolo::Off), Recorded::Tell(Yolo::On { until: None }));
        assert!(yolo.is_on());
        assert_eq!(yolo.recorded(2, Yolo::Off), Recorded::Refused);
        assert!(!yolo.is_on());
    }
}
