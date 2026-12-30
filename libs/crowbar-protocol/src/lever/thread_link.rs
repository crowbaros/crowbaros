use super::{ForkMessage, ForkPoint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkTarget<'a> {
    Thread(&'a str),
    Message(&'a str, ForkPoint),
    Goal(&'a str, &'a str),
    InvalidThread,
    Other,
}

pub(super) fn valid_thread_id(id: &str) -> bool {
    id.strip_prefix("t-")
        .is_some_and(|key| !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn valid_goal_id(id: &str) -> bool {
    id.strip_prefix("g-").is_some_and(|key| {
        !key.is_empty() && key.len() <= 126 && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// Formats a link to a goal in the conversation that owns it.
pub fn goal_link(thread_id: &str, goal: &str) -> Option<String> {
    (valid_thread_id(thread_id) && valid_goal_id(goal)).then(|| format!("crowbar-thread://{thread_id}#goal-{goal}"))
}

fn parse_positive<T: std::str::FromStr>(raw: &str) -> Option<T> {
    if raw.is_empty() || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<T>().ok()
}

fn parse_fragment(fragment: &str) -> Option<ForkPoint> {
    let rest = fragment.strip_prefix("turn-")?;
    if let Some((turn, suffix)) = rest.split_once('-') {
        let turn = parse_positive::<u64>(turn)?;
        if suffix == "reply" {
            return Some(ForkPoint {
                turn,
                message: ForkMessage::Reply,
            });
        }
        let steer = suffix.strip_prefix("steer-").and_then(parse_positive::<u32>)?;
        return Some(ForkPoint {
            turn,
            message: ForkMessage::Steer(steer - 1),
        });
    }
    Some(ForkPoint {
        turn: parse_positive::<u64>(rest)?,
        message: ForkMessage::Message,
    })
}

/// Formats the `#turn-...` anchor fragment for a message inside a thread.
pub fn message_fragment(point: ForkPoint) -> Option<String> {
    if point.turn == 0 {
        return None;
    }
    match point.message {
        ForkMessage::Message => Some(format!("turn-{}", point.turn)),
        ForkMessage::Steer(index) => Some(format!("turn-{}-steer-{}", point.turn, index.checked_add(1)?)),
        ForkMessage::Reply => Some(format!("turn-{}-reply", point.turn)),
    }
}

/// Formats a deep link to a specific message inside a local thread.
pub fn message_link(thread_id: &str, point: ForkPoint) -> Option<String> {
    if !valid_thread_id(thread_id) {
        return None;
    }
    let fragment = message_fragment(point)?;
    Some(format!("crowbar-thread://{thread_id}#{fragment}"))
}

impl<'a> LinkTarget<'a> {
    pub fn parse(destination: &'a str) -> Self {
        const SCHEME: &str = "crowbar-thread";
        if let Some(rest) = destination
            .strip_prefix(SCHEME)
            .and_then(|rest| rest.strip_prefix("://"))
        {
            if let Some((id, fragment)) = rest.split_once('#') {
                if valid_thread_id(id)
                    && let Some(goal) = fragment.strip_prefix("goal-").filter(|goal| valid_goal_id(goal))
                {
                    return Self::Goal(id, goal);
                }
                if valid_thread_id(id)
                    && let Some(point) = parse_fragment(fragment)
                {
                    return Self::Message(id, point);
                }
                return Self::InvalidThread;
            }
            if valid_thread_id(rest) {
                return Self::Thread(rest);
            }
            return Self::InvalidThread;
        }
        let trimmed = destination.trim_start();
        if let Some((name, rest)) = trimmed.split_at_checked(SCHEME.len())
            && name.eq_ignore_ascii_case(SCHEME)
            && (rest.contains(':') || rest.starts_with("//"))
        {
            Self::InvalidThread
        } else {
            Self::Other
        }
    }

    pub fn thread_id(self) -> Option<&'a str> {
        match self {
            Self::Thread(id) | Self::Message(id, _) | Self::Goal(id, _) => Some(id),
            Self::InvalidThread | Self::Other => None,
        }
    }

    pub fn goal_id(self) -> Option<&'a str> {
        match self {
            Self::Goal(_, id) => Some(id),
            _ => None,
        }
    }

    pub fn point(self) -> Option<ForkPoint> {
        match self {
            Self::Message(_, point) => Some(point),
            Self::Thread(_) | Self::Goal(..) | Self::InvalidThread | Self::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ForkMessage, ForkPoint, LinkTarget, goal_link, message_link};

    #[test]
    fn a_goal_link_selects_only_a_goal_in_its_owning_thread() {
        for id in ["t-1", "t-abc123"] {
            for goal in ["g-ref", "g-0", &format!("g-{}", "x".repeat(126))] {
                let url = goal_link(id, goal).unwrap();
                let target = LinkTarget::parse(&url);
                assert_eq!(target, LinkTarget::Goal(id, goal));
                assert_eq!(target.thread_id(), Some(id));
                assert_eq!(target.goal_id(), Some(goal));
                assert_eq!(target.point(), None);
            }
        }
        assert!(goal_link("other", "g-1").is_none());
        for invalid in [
            "",
            "x",
            "g-",
            "g-１",
            "g-1#",
            "g-1#turn-1",
            "g-2?",
            "g-%31",
            "g-1/",
            "g-2\n",
            &format!("g-{}", "x".repeat(127)),
        ] {
            assert!(goal_link("t-1", invalid).is_none());
            let url = format!("crowbar-thread://t-1#goal-{invalid}");
            assert_eq!(LinkTarget::parse(&url), LinkTarget::InvalidThread);
        }
    }

    #[test]
    fn only_a_local_thread_id_is_a_thread_destination() {
        assert_eq!(
            LinkTarget::parse("crowbar-thread://t-51c79fa368ab"),
            LinkTarget::Thread("t-51c79fa368ab")
        );
        for destination in [
            "crowbar-thread://",
            "crowbar-thread://t-",
            "crowbar-thread://other",
            "crowbar-thread://t-1/",
            "crowbar-thread://t-1#turn",
            "crowbar-thread://t-1#turn-0",
            "crowbar-thread://t-1#turn-01",
            "crowbar-thread://t-1#turn-1-steer-0",
            "crowbar-thread://t-1#turn-1-steer-01",
            "crowbar-thread://t-1#turn-1-extra",
            "crowbar-thread://t-1#turn-1#turn-2",
            "crowbar-thread://t-1?q",
            "crowbar-thread://t-1@example.org",
            "crowbar-thread://t-1:80",
            "crowbar-thread://t-%31",
            "crowbar-thread://t-１",
            "crowbar-thread://t-1\t",
            " crowbar-thread://t-1",
            "CROWBAR-THREAD://t-1",
            "crowbar-thread:/t-1",
            "crowbar-thread//t-1",
            "crowbar-thread+https://t-1",
        ] {
            assert_eq!(
                LinkTarget::parse(destination),
                LinkTarget::InvalidThread,
                "{destination:?}"
            );
        }
        for url in [
            "https://example.org/crowbar-thread://t-1",
            "mailto:alex@example.org",
            "crowbar-thread.md",
        ] {
            assert_eq!(LinkTarget::parse(url), LinkTarget::Other);
        }
    }

    #[test]
    fn message_links_round_trip_for_every_variant_and_turn_range() {
        for id in ["t-0", "t-51c79fa368ab", "t-z9"] {
            for turn in [1u64, 2, 10, 999, u64::MAX] {
                for message in [
                    ForkMessage::Message,
                    ForkMessage::Reply,
                    ForkMessage::Steer(0),
                    ForkMessage::Steer(1),
                    ForkMessage::Steer(42),
                    ForkMessage::Steer(u32::MAX - 1),
                ] {
                    let point = ForkPoint { turn, message };
                    let url = message_link(id, point).unwrap();
                    assert_eq!(LinkTarget::parse(&url), LinkTarget::Message(id, point));
                    assert_eq!(LinkTarget::parse(&url).thread_id(), Some(id));
                    assert_eq!(LinkTarget::parse(&url).point(), Some(point));
                }
            }
        }
        assert!(
            message_link(
                "t-abc",
                ForkPoint {
                    turn: 0,
                    message: ForkMessage::Message,
                }
            )
            .is_none()
        );
        assert!(
            message_link(
                "not-a-thread",
                ForkPoint {
                    turn: 1,
                    message: ForkMessage::Message,
                }
            )
            .is_none()
        );
        assert!(
            message_link(
                "t-abc",
                ForkPoint {
                    turn: 1,
                    message: ForkMessage::Steer(u32::MAX),
                }
            )
            .is_none()
        );
    }
}
