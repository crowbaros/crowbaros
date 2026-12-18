use super::{ForkMessage, ForkPoint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkTarget<'a> {
    Thread(&'a str),
    Message(&'a str, ForkPoint),
    InvalidThread,
    Other,
}

fn valid_thread_id(id: &str) -> bool {
    id.strip_prefix("t-")
        .is_some_and(|key| !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn parse_positive_u64(raw: &str) -> Option<u64> {
    if raw.is_empty() || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok().filter(|&n| n > 0)
}

fn parse_positive_u32(raw: &str) -> Option<u32> {
    if raw.is_empty() || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok().filter(|&n| n > 0)
}

fn parse_fragment(fragment: &str) -> Option<ForkPoint> {
    let rest = fragment.strip_prefix("turn-")?;
    if let Some((turn, suffix)) = rest.split_once('-') {
        let turn = parse_positive_u64(turn)?;
        if suffix == "reply" {
            return Some(ForkPoint {
                turn,
                message: ForkMessage::Reply,
            });
        }
        let steer = suffix.strip_prefix("steer-").and_then(parse_positive_u32)?;
        return Some(ForkPoint {
            turn,
            message: ForkMessage::Steer(steer - 1),
        });
    }
    Some(ForkPoint {
        turn: parse_positive_u64(rest)?,
        message: ForkMessage::Message,
    })
}

/// Formats a deep link to a specific message inside a local thread.
pub fn message_link(thread_id: &str, point: ForkPoint) -> Option<String> {
    if !valid_thread_id(thread_id) || point.turn == 0 {
        return None;
    }
    match point.message {
        ForkMessage::Message => Some(format!("crowbar-thread://{thread_id}#turn-{}", point.turn)),
        ForkMessage::Steer(index) => Some(format!(
            "crowbar-thread://{thread_id}#turn-{}-steer-{}",
            point.turn,
            index.checked_add(1)?
        )),
        ForkMessage::Reply => Some(format!("crowbar-thread://{thread_id}#turn-{}-reply", point.turn)),
    }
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
            Self::Thread(id) | Self::Message(id, _) => Some(id),
            Self::InvalidThread | Self::Other => None,
        }
    }

    pub fn point(self) -> Option<ForkPoint> {
        match self {
            Self::Message(_, point) => Some(point),
            Self::Thread(_) | Self::InvalidThread | Self::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ForkMessage, ForkPoint, LinkTarget, message_link};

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
    fn message_links_round_trip_through_link_target_parse() {
        for (turn, message, expected) in [
            (1, ForkMessage::Message, "crowbar-thread://t-51c79fa368ab#turn-1"),
            (
                3,
                ForkMessage::Steer(0),
                "crowbar-thread://t-51c79fa368ab#turn-3-steer-1",
            ),
            (
                12,
                ForkMessage::Steer(4),
                "crowbar-thread://t-51c79fa368ab#turn-12-steer-5",
            ),
            (2, ForkMessage::Reply, "crowbar-thread://t-51c79fa368ab#turn-2-reply"),
        ] {
            let point = ForkPoint { turn, message };
            let url = message_link("t-51c79fa368ab", point).unwrap();
            assert_eq!(url, expected);
            assert_eq!(LinkTarget::parse(&url), LinkTarget::Message("t-51c79fa368ab", point));
            assert_eq!(LinkTarget::parse(&url).thread_id(), Some("t-51c79fa368ab"));
            assert_eq!(LinkTarget::parse(&url).point(), Some(point));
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
