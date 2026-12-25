// SPDX-License-Identifier: MIT
//! When to look for updates. Times are seconds since the Unix epoch, read
//! from the wall clock, so a check that came due while the machine slept is
//! seen on waking.

use crate::network::Routes;

pub(crate) const INTERVAL: u64 = 6 * 60 * 60;
pub(crate) const FIRST_RETRY: u64 = 60;
pub(crate) const RETRY: u64 = 15 * 60;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    failed: Option<u64>,
    failures: u32,
    longest: u64,
    routes: Routes,
}

impl Plan {
    pub(crate) fn is_due(&self, now: u64, checked: u64, up: u64) -> bool {
        match self.failed {
            Some(failed) => !waits(now, failed, self.patience()),
            None => !waits(now, checked, INTERVAL.min(up)),
        }
    }

    pub(crate) fn on_network(&mut self, routes: Routes) {
        if routes != self.routes {
            if !routes.is_empty() {
                self.failures = 0;
            }
            self.routes = routes;
        }
    }

    pub(crate) fn checked(&mut self) {
        self.failed = None;
        self.failures = 0;
    }

    pub(crate) fn check_failed(&mut self, now: u64, longest: u64) {
        let in_a_row = |failed| waits(now, failed, self.patience() + RETRY);
        self.failures = if self.failed.is_some_and(in_a_row) {
            self.failures.saturating_add(1)
        } else {
            1
        };
        self.failed = Some(now);
        self.longest = longest;
    }

    fn patience(&self) -> u64 {
        match self.failures.checked_sub(1) {
            Some(doubled) => FIRST_RETRY
                .saturating_mul(1u64.checked_shl(doubled).unwrap_or(u64::MAX))
                .min(self.longest),
            None => 0,
        }
    }
}

fn waits(now: u64, since: u64, wait: u64) -> bool {
    now >= since && now - since < wait
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const LOOK: u64 = 60;

    fn routes(gateway: u8) -> Routes {
        (gateway > 0)
            .then(|| ("eth0".to_string(), gateway.to_string()))
            .into_iter()
            .collect()
    }

    #[test]
    fn a_check_that_keeps_failing_waits_twice_as_long_each_time_up_to_the_longest_it_may() {
        for (longest, expected) in [
            (RETRY, [1, 2, 4, 8, 15, 15, 15, 15, 15, 15, 15]),
            (INTERVAL, [1, 2, 4, 8, 16, 32, 64, 128, 256, 360, 360]),
        ] {
            let mut plan = Plan::default();
            plan.on_network(routes(1));
            let mut now = 1_000_000_000;
            let mut waited = Vec::new();
            for _ in expected {
                plan.check_failed(now, longest);
                let wait = (0..).find(|wait| plan.is_due(now + wait, now, u64::MAX)).unwrap();
                waited.push(wait / 60);
                now += wait;
            }
            assert_eq!(waited, expected);
            now += 2 * RETRY;
            plan.check_failed(now, longest);
            assert!(plan.is_due(now + FIRST_RETRY, 0, u64::MAX));
        }
    }

    #[test]
    fn a_start_of_the_machine_since_the_last_check_makes_one_due() {
        let mut plan = Plan::default();
        let now = 1_000_000_000;
        assert!(!plan.is_due(now, now - 600, 601));
        assert!(plan.is_due(now, now - 600, 599));
        plan.check_failed(now, RETRY);
        assert!(!plan.is_due(now + FIRST_RETRY - 1, now - 600, 599));
    }

    #[test]
    fn a_check_that_failed_is_due_once_the_network_is_back_and_not_when_it_goes() {
        let mut plan = Plan::default();
        plan.on_network(routes(1));
        let now = 1_000_000_000;
        for failed in 0..5 {
            plan.check_failed(now + failed, RETRY);
        }
        let now = now + LOOK;
        assert!(!plan.is_due(now, 0, u64::MAX));
        plan.on_network(routes(1));
        assert!(!plan.is_due(now, 0, u64::MAX));
        plan.on_network(routes(0));
        assert!(!plan.is_due(now, 0, u64::MAX));
        plan.on_network(routes(1));
        assert!(plan.is_due(now, now, u64::MAX));
        plan.check_failed(now, RETRY);
        assert!(!plan.is_due(now, 0, u64::MAX) && plan.is_due(now + FIRST_RETRY, 0, u64::MAX));
    }

    #[test]
    fn another_network_brings_no_check_before_its_time_when_the_last_one_went_well() {
        let mut plan = Plan::default();
        plan.checked();
        plan.on_network(routes(2));
        assert!(!plan.is_due(INTERVAL - 1, 0, u64::MAX));
        assert!(plan.is_due(INTERVAL, 0, u64::MAX));
    }

    proptest! {
        #[test]
        fn a_check_is_never_held_off_longer_than_it_may_be_nor_made_more_than_once_a_minute(
            looks in prop::collection::vec(
                (0u64..2 * INTERVAL, prop::bool::weighted(0.2), 0u8..3, prop::sample::select(vec![None, Some(RETRY), Some(INTERVAL)])),
                1..80,
            ),
        ) {
            let mut plan = Plan::default();
            let mut now = 1_000_000_000u64;
            let mut checked = 0;
            let mut last: Option<(u64, Option<u64>)> = None;
            for (moved, back, gateway, failed) in looks {
                now = if back { now - moved } else { now + LOOK.max(moved / 40) };
                plan.on_network(routes(gateway));
                let due = plan.is_due(now, checked, u64::MAX);
                if let Some((at, failed)) = last {
                    if now < at || now - at >= failed.unwrap_or(INTERVAL) {
                        prop_assert!(due);
                    } else if failed.is_none() {
                        prop_assert!(!due);
                    }
                } else {
                    prop_assert!(due);
                }
                if due {
                    if let Some(longest) = failed {
                        plan.check_failed(now, longest);
                    } else {
                        plan.checked();
                        checked = now;
                    }
                    prop_assert!(!plan.is_due(now, checked, u64::MAX));
                    last = Some((now, failed));
                }
            }
        }
    }
}
