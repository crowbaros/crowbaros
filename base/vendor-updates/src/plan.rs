// SPDX-License-Identifier: MIT
//! When to look for updates. A check that was whole is counted from its time
//! on the wall clock, so that one that came due while the machine slept is
//! seen on waking. Everything else is measured in seconds since the machine
//! started, its sleep included, which no change of the clock moves.

use crate::network::Routes;

pub(crate) const INTERVAL: u64 = 6 * 60 * 60;
pub(crate) const SHORTEST: u64 = 60;
pub(crate) const RETRY: u64 = 15 * 60;

#[derive(Debug, Default)]
pub(crate) struct Plan {
    ended: Option<u64>,
    missed: Option<Missed>,
    routes: Routes,
    is_on_another_route: bool,
}

#[derive(Clone, Copy, Debug)]
struct Missed {
    complete_at: u64,
    wait: u64,
    early_wait: u64,
}

impl Plan {
    pub(crate) fn is_due(&self, now: u64, up: u64, complete_at: u64) -> bool {
        let waited = self.ended.map_or(u64::MAX, |ended| up.saturating_sub(ended));
        let is_over = match self.missed_since(complete_at) {
            Some(missed) => waited >= missed.wait || self.is_on_another_route && waited >= missed.early_wait,
            None => now < complete_at || now - complete_at >= INTERVAL.min(up),
        };
        is_over && waited >= SHORTEST
    }

    pub(crate) fn on_network(&mut self, routes: Routes) {
        if routes != self.routes {
            self.is_on_another_route = !routes.is_empty();
            self.routes = routes;
        }
    }

    pub(crate) fn checked(&mut self, up: u64) {
        self.end(up, None);
    }

    pub(crate) fn check_failed(&mut self, up: u64, complete_at: u64, longest: u64) {
        let waited = self.ended.map_or(u64::MAX, |ended| up.saturating_sub(ended));
        let before = self
            .missed_since(complete_at)
            .filter(|missed| waited < missed.wait + RETRY);
        let missed = Missed {
            complete_at,
            wait: before.map_or(SHORTEST, |missed| longest.min(2 * missed.wait)),
            early_wait: before.map_or(SHORTEST, |missed| {
                let times = if self.is_on_another_route { 2 } else { 1 };
                longest.min(times * missed.early_wait)
            }),
        };
        self.end(up, Some(missed));
    }

    fn missed_since(&self, complete_at: u64) -> Option<Missed> {
        self.missed.filter(|missed| missed.complete_at == complete_at)
    }

    fn end(&mut self, up: u64, missed: Option<Missed>) {
        self.ended = Some(up);
        self.missed = missed;
        self.is_on_another_route = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const START: u64 = 1_000_000_000;
    const UP: u64 = 9_000_000;
    const DAY: u64 = 24 * 60 * 60;

    fn routes(gateway: u8) -> Routes {
        (gateway > 0)
            .then(|| ("eth0".to_string(), gateway.to_string()))
            .into_iter()
            .collect()
    }

    fn wait(plan: &Plan, up: u64) -> u64 {
        (0..).find(|wait| plan.is_due(START, up + wait, 0)).unwrap()
    }

    #[test]
    fn a_check_that_keeps_failing_waits_twice_as_long_each_time_up_to_the_longest_it_may() {
        for (longest, expected) in [
            (RETRY, [1, 2, 4, 8, 15, 15, 15, 15, 15, 15, 15]),
            (INTERVAL, [1, 2, 4, 8, 16, 32, 64, 128, 256, 360, 360]),
        ] {
            let mut plan = Plan::default();
            plan.on_network(routes(1));
            let mut up = UP;
            for minutes in expected {
                plan.check_failed(up, 0, longest);
                assert_eq!(wait(&plan, up), minutes * 60);
                up += minutes * 60;
            }
            up += 2 * RETRY;
            plan.check_failed(up, 0, longest);
            assert_eq!(wait(&plan, up), SHORTEST);
        }
    }

    #[test]
    fn a_side_that_answers_after_hours_without_a_network_only_doubles_the_wait() {
        let mut plan = Plan::default();
        plan.on_network(routes(0));
        let mut up = UP;
        for _ in 0..10 {
            plan.check_failed(up, 0, RETRY);
            up += wait(&plan, up);
        }
        plan.on_network(routes(1));
        for minutes in [30, 60, 120, 240, 360, 360] {
            plan.check_failed(up, 0, INTERVAL);
            assert_eq!(wait(&plan, up), minutes * 60);
            up += minutes * 60;
        }
        plan.check_failed(up, 0, RETRY);
        assert_eq!(wait(&plan, up), RETRY);
    }

    #[test]
    fn a_start_of_the_machine_since_the_last_check_makes_one_due() {
        let mut plan = Plan::default();
        assert!(!plan.is_due(START, 601, START - 600));
        assert!(plan.is_due(START, 599, START - 600));
        plan.check_failed(599, START - 600, RETRY);
        assert!(!plan.is_due(START, 599 + SHORTEST - 1, START - 600));
    }

    #[test]
    fn a_network_that_is_back_brings_one_check_early_and_each_later_one_waits_twice_as_long() {
        let mut plan = Plan::default();
        plan.on_network(routes(1));
        let mut up = UP;
        for _ in 0..9 {
            plan.check_failed(up, 0, INTERVAL);
            up += wait(&plan, up);
        }
        plan.check_failed(up, 0, INTERVAL);
        for minutes in [1, 2, 4, 8] {
            plan.on_network(routes(1));
            assert_eq!(wait(&plan, up), INTERVAL);
            plan.on_network(routes(0));
            assert_eq!(wait(&plan, up), INTERVAL);
            plan.on_network(routes(1));
            assert_eq!(wait(&plan, up), minutes * 60);
            up += minutes * 60;
            plan.check_failed(up, 0, INTERVAL);
        }
    }

    #[test]
    fn a_whole_look_since_a_check_that_failed_counts_in_its_place() {
        for longest in [RETRY, INTERVAL] {
            let mut plan = Plan::default();
            plan.on_network(routes(1));
            plan.check_failed(UP, 0, longest);
            plan.on_network(routes(2));
            let looked = START + 30;
            assert!(!plan.is_due(looked + INTERVAL - 1, UP + INTERVAL, looked));
            assert!(plan.is_due(looked + INTERVAL, UP + INTERVAL, looked));
            plan.check_failed(UP + 90, looked, longest);
            assert!(plan.is_due(looked, UP + 90 + SHORTEST, looked));
        }
    }

    proptest! {
        #[test]
        fn each_wait_is_twice_the_one_before_or_the_longest_it_may_be(
            failures in prop::collection::vec(
                (prop::sample::select(vec![RETRY, INTERVAL]), 0..RETRY),
                1..60,
            ),
        ) {
            let mut plan = Plan::default();
            let (mut up, mut before) = (UP, None);
            for (longest, late) in failures {
                plan.check_failed(up, 0, longest);
                let wait = before.map_or(SHORTEST, |before: u64| longest.min(2 * before));
                prop_assert!(!plan.is_due(START, up + wait - 1, 0));
                prop_assert!(plan.is_due(START, up + wait, 0));
                up += wait + late;
                before = Some(wait);
            }
        }

        #[test]
        fn a_check_is_never_held_off_longer_than_it_may_be_nor_made_within_a_minute_of_another(
            looks in prop::collection::vec(
                (
                    prop_oneof![0u64..=60, 0u64..2 * INTERVAL],
                    prop::option::weighted(0.1, 0u64..START * 2),
                    0u8..3,
                    prop::sample::select(vec![None, Some(RETRY), Some(INTERVAL)]),
                    0u64..300,
                ),
                1..120,
            ),
        ) {
            let mut plan = Plan::default();
            let (mut now, mut up, mut complete_at) = (START, UP, 0);
            let mut last: Option<(u64, Option<u64>)> = None;
            for (passed, clock_set_to, gateway, failed, takes) in looks {
                up += passed;
                now = clock_set_to.unwrap_or(now + passed);
                plan.on_network(routes(gateway));
                let is_due = plan.is_due(now, up, complete_at);
                match last {
                    Some((ended, _)) if up - ended < SHORTEST => prop_assert!(!is_due),
                    Some((ended, Some(most))) => prop_assert!(is_due || up - ended < most),
                    Some((_, None)) => prop_assert_eq!(is_due, now < complete_at || now - complete_at >= INTERVAL),
                    None => prop_assert_eq!(is_due, now >= INTERVAL),
                }
                if is_due {
                    let began = now;
                    up += takes;
                    now += takes;
                    let most = failed.map(|longest| {
                        let before = last.and_then(|(_, most)| most);
                        before.map_or(SHORTEST, |before| longest.min(2 * before))
                    });
                    match failed {
                        Some(longest) => plan.check_failed(up, complete_at, longest),
                        None => {
                            plan.checked(up);
                            complete_at = began;
                        }
                    }
                    last = Some((up, most));
                }
            }
        }

        #[test]
        fn routes_that_come_and_go_all_day_bring_few_checks_more(
            looks in prop::collection::vec((1u64..=60, 0u8..3), 24 * 60),
            longest in prop::sample::select(vec![
                vec![RETRY],
                vec![INTERVAL],
                vec![RETRY, INTERVAL],
            ]),
        ) {
            let mut plan = Plan::default();
            let (mut up, mut checks) = (UP, 0);
            for (passed, gateway) in looks.iter().cycle() {
                up += passed;
                if up >= UP + DAY {
                    break;
                }
                plan.on_network(routes(*gateway));
                if plan.is_due(START, up, 0) {
                    plan.check_failed(up, 0, longest[checks % longest.len()]);
                    checks += 1;
                }
            }
            let most = if longest.contains(&RETRY) { DAY / RETRY + 8 } else { 20 };
            prop_assert!(checks as u64 <= most, "{checks}");
        }
    }
}
