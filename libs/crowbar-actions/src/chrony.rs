// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of chrony, which keeps the clock right: the command
//! that reads its state and the reader of what it prints.

/// The program that reads chrony's state, by path.
pub const PROGRAM_PATH: &str = "/usr/bin/chronyc";

/// The arguments that print whether the clock is synced, for
/// [`read_tracking`]: comma-separated, with addresses left as numbers.
pub const TRACKING_ARGS: [&str; 3] = ["-n", "-c", "tracking"];

/// What chrony says of the clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracking {
    /// Whether the clock follows a time server.
    pub synced: bool,
    /// When a time server last set or confirmed the clock, in Unix seconds.
    pub last_sync: Option<i64>,
}

/// Reads one line of `chronyc -c tracking`, or `None` when it is not one.
/// chrony gives a reference time of zero until its first sync.
pub fn read_tracking(text: &str) -> Option<Tracking> {
    let fields: Vec<&str> = text.trim_end().split(',').collect();
    let [_, _, _, reference, .., leap] = fields.as_slice() else {
        return None;
    };
    if fields.len() != 14 {
        return None;
    }
    let seconds: i64 = reference.split('.').next()?.parse().ok()?;
    let last_sync = (seconds > 0).then_some(seconds);
    let synced = match *leap {
        "Normal" | "Insert second" | "Delete second" => last_sync.is_some(),
        "Not synchronised" => false,
        _ => return None,
    };
    Some(Tracking { synced, last_sync })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const SYNCED: &str = "179F10C2,192.0.2.194,3,1797922702.142091512,0.003865656,-0.001383743,0.001383743,0.000,311.082,1000000.000,0.059620846,8.510388374,2.0,Normal\n";
    const WAITING: &str = "00000000,,0,0.000000000,0.000000000,0.000000000,0.000000000,0.000,0.000,0.000,1.000000000,1.000000000,0.0,Not synchronised\n";

    #[test]
    fn chronys_own_lines_are_read() {
        assert_eq!(
            read_tracking(SYNCED),
            Some(Tracking {
                synced: true,
                last_sync: Some(1_797_922_702)
            })
        );
        assert_eq!(
            read_tracking(WAITING),
            Some(Tracking {
                synced: false,
                last_sync: None
            })
        );
    }

    #[test]
    fn a_clock_that_lost_its_servers_keeps_the_time_it_last_synced() {
        let lost = SYNCED.replace("Normal", "Not synchronised");
        assert_eq!(
            read_tracking(&lost),
            Some(Tracking {
                synced: false,
                last_sync: Some(1_797_922_702)
            })
        );
    }

    proptest! {
        #[test]
        fn a_clock_is_never_synced_without_a_time_it_synced(text in "([0-9A-Fa-z.-]{0,12},){13}(Normal|Not synchronised|Insert second)") {
            if let Some(tracking) = read_tracking(&text) {
                prop_assert!(!tracking.synced || tracking.last_sync.is_some());
            }
        }

        #[test]
        fn any_other_text_is_no_reading(text in "[^,]{0,60}(,[^,]{0,6}){0,11}") {
            prop_assert_eq!(read_tracking(&text), None);
        }
    }
}
