// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of chrony, which keeps the clock right: the command
//! that reads its state and the reader of what it prints.

/// The program that reads chrony's state, by path.
pub const PROGRAM_PATH: &str = "/usr/bin/chronyc";

/// The arguments that print the clock's state and then each time server's,
/// for [`read_state`]: comma-separated, with addresses left as numbers.
pub const STATE_ARGS: [&str; 5] = ["-n", "-c", "-m", "tracking", "sources"];

/// What chrony says of the clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// Whether the clock follows a time server that still answers.
    pub synced: bool,
    /// When a time server last set or confirmed the clock, in Unix seconds.
    pub last_sync: Option<i64>,
}

/// Reads what [`STATE_ARGS`] print, or `None` when it is something else.
/// chrony goes on calling a clock `Normal` after its servers are gone, so the
/// clock is synced only while a server is also selected (`*`). The reference
/// time is zero until the first sync.
pub fn read_state(text: &str) -> Option<State> {
    let mut lines = text.lines();
    let fields: Vec<&str> = lines.next()?.split(',').collect();
    let [_, _, _, reference, .., leap] = fields.as_slice() else {
        return None;
    };
    if fields.len() != 14 {
        return None;
    }
    let seconds: i64 = reference.split('.').next()?.parse().ok()?;
    let last_sync = (seconds > 0).then_some(seconds);
    let follows = match *leap {
        "Normal" | "Insert second" | "Delete second" => last_sync.is_some(),
        "Not synchronised" => false,
        _ => return None,
    };
    let selected = lines.any(|line| line.split(',').nth(1) == Some("*"));
    Some(State {
        synced: follows && selected,
        last_sync,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const WAITING: &str = "00000000,,0,0.000000000,0.000000000,0.000000000,0.000000000,0.000,0.000,0.000,1.000000000,1.000000000,0.0,Not synchronised\n";
    const SYNCED: &str = "7F000001,127.0.0.1,9,1797925324.578103017,-0.000003467,-0.000000189,0.000000273,-0.161,-0.009,0.280,0.000008236,0.000002635,1.0,Normal\n^,*,127.0.0.1,8,0,377,1,-0.000000247,-0.000000436,0.000004135\n";
    const LOST: &str = "7F000001,127.0.0.1,9,1797925324.578103017,0.000000072,-0.000000189,0.000000273,-0.161,-0.009,0.280,0.000008236,0.000031007,1.0,Normal\n^,?,127.0.0.1,8,0,0,23,-0.000000247,-0.000000436,0.000004135\n";
    const AT: Option<i64> = Some(1_797_925_324);

    #[test]
    fn what_chrony_prints_waiting_synced_and_after_its_server_is_gone_is_told_apart() {
        for (text, synced, last_sync) in [(WAITING, false, None), (SYNCED, true, AT), (LOST, false, AT)] {
            assert_eq!(read_state(text), Some(State { synced, last_sync }), "{text}");
        }
    }

    proptest! {
        #[test]
        fn a_clock_is_never_synced_without_a_selected_server_and_a_time_it_synced(
            tracking in "([0-9A-Fa-z.-]{0,12},){13}(Normal|Not synchronised|Insert second)",
            states in proptest::collection::vec("[*?+x~-]", 0..4),
        ) {
            let sources: String = states.iter().map(|state| format!("\n^,{state},192.0.2.1,2,6,17,1,0,0,0")).collect();
            if let Some(state) = read_state(&format!("{tracking}{sources}"))
                && state.synced
            {
                prop_assert!(state.last_sync.is_some());
                prop_assert!(states.iter().any(|state| state == "*"));
            }
        }

        #[test]
        fn any_other_text_is_no_reading(text in "[^,\n]{0,60}(,[^,\n]{0,6}){0,11}") {
            prop_assert_eq!(read_state(&text), None);
        }
    }
}
