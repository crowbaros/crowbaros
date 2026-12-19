// SPDX-License-Identifier: MIT
//! When to look up vendors' releases, and when to tell the person what is
//! available. Times are seconds since the Unix epoch, read from the wall
//! clock, so a check that came due while the machine slept is seen on waking.

use crowbar_actions::vendor_apps::{VendorAppCheckResult, VendorAppCheckStatus};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How long a check that reached a vendor holds.
pub(crate) const INTERVAL: u64 = 6 * 60 * 60;
/// How long after a first check that reached no vendor the next one waits.
/// Each further one in a row waits twice as long, up to [`RETRY`].
pub(crate) const FIRST_RETRY: u64 = 60;
/// The longest wait after a check that reached no vendor.
pub(crate) const RETRY: u64 = 15 * 60;
/// How long after a card went unseen the person is told again. Each further
/// card in a row that goes unseen waits twice as long, up to [`INTERVAL`].
pub(crate) const RESEND: u64 = 15 * 60;

/// How long the `count`th of a run of misses waits: `first`, doubled for each
/// miss before it, and never more than `most`.
pub(crate) fn backoff(first: u64, most: u64, count: u32) -> u64 {
    first
        .saturating_mul(1u64.checked_shl(count.saturating_sub(1)).unwrap_or(u64::MAX))
        .min(most)
}

/// What the service remembers between checks, and across restarts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Plan {
    /// When the last check that reached a vendor ended.
    checked: Option<u64>,
    /// When the last check that reached no vendor ended, since the last that did.
    failed: Option<u64>,
    /// How many checks in a row reached no vendor.
    failures: u32,
    /// Each app with a release available, and that release.
    available: BTreeMap<String, String>,
    /// The releases of each app the person was told of since its card last
    /// went unseen, kept until the app is up to date or no longer installed.
    announced: BTreeMap<String, BTreeSet<String>>,
    /// When the last card went unseen.
    unseen: Option<u64>,
    /// How many cards in a row went unseen since the person last saw one.
    unseens: u32,
    /// Whether a card was sent and not yet known to be seen or unseen.
    unconfirmed: bool,
}

/// What to do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// Look up the releases.
    Check,
    /// Tell the person of these apps and releases.
    Notify(BTreeMap<String, String>),
}

impl Plan {
    /// What to do at `now`, if anything.
    pub(crate) fn next(&self, now: u64) -> Option<Act> {
        if self.due(now) {
            return Some(Act::Check);
        }
        let resend = backoff(RESEND, INTERVAL, self.unseens);
        let quiet = self.unseen.is_some_and(|unseen| waited(now, unseen, resend));
        let news = self.available.iter().any(|(name, release)| !self.told(name, release));
        (news && !quiet).then(|| Act::Notify(self.available.clone()))
    }

    fn told(&self, name: &str, release: &str) -> bool {
        self.announced
            .get(name)
            .is_some_and(|releases| releases.contains(release))
    }

    fn due(&self, now: u64) -> bool {
        let retry = backoff(FIRST_RETRY, RETRY, self.failures);
        if self.failed.is_some_and(|failed| waited(now, failed, retry)) {
            return false;
        }
        !self.checked.is_some_and(|checked| waited(now, checked, INTERVAL))
    }

    /// A check ended at `now` with `result`. It reached no vendor when a
    /// vendor was out of reach and none answered, and then counts as
    /// [`Self::check_failed`].
    pub(crate) fn checked(&mut self, now: u64, result: &VendorAppCheckResult) {
        let has = |status: VendorAppCheckStatus| result.results.iter().any(|item| item.status == status);
        let answered = has(VendorAppCheckStatus::Available) || has(VendorAppCheckStatus::UpToDate);
        if has(VendorAppCheckStatus::Unreachable) && !answered {
            self.check_failed(now);
            return;
        }
        let mut available: BTreeMap<String, String> = result
            .available()
            .map(|(name, release)| (name.to_string(), release.to_string()))
            .collect();
        for item in &result.results {
            if matches!(
                item.status,
                VendorAppCheckStatus::Unreachable | VendorAppCheckStatus::Failed
            ) && let Some(release) = self.available.get(&item.name)
            {
                available.insert(item.name.clone(), release.clone());
            }
        }
        self.available = available;
        self.announced.retain(|name, _| {
            result.results.iter().any(|item| {
                &item.name == name
                    && !matches!(
                        item.status,
                        VendorAppCheckStatus::UpToDate | VendorAppCheckStatus::UpdatesItself
                    )
            })
        });
        if self.available.is_empty() {
            self.seen();
        }
        self.checked = Some(now);
        self.failed = None;
        self.failures = 0;
    }

    /// A check ended at `now` without reaching a vendor. One long after the
    /// last such check, as after sleep or a restart, starts the back-off again.
    pub(crate) fn check_failed(&mut self, now: u64) {
        let fresh = self.failed.is_none_or(|failed| !waited(now, failed, 2 * RETRY));
        self.failures = if fresh { 1 } else { self.failures.saturating_add(1) };
        self.failed = Some(now);
    }

    /// The person was shown what [`Act::Notify`] named.
    pub(crate) fn notified(&mut self, shown: BTreeMap<String, String>) {
        for (name, release) in shown {
            self.announced.entry(name).or_default().insert(release);
        }
        self.unconfirmed = true;
    }

    /// The service started again at `now`: a card sent before and not known
    /// to be seen may have gone unseen, so it counts as unseen now.
    pub(crate) fn restarted(&mut self, now: u64) {
        if self.unconfirmed {
            self.unseen(now);
        }
    }

    /// The card went at `now` without the person seeing it, or could not be
    /// shown: they are told again after [`RESEND`], or longer if the cards
    /// before it went unseen too.
    pub(crate) fn unseen(&mut self, now: u64) {
        self.unconfirmed = false;
        self.announced.clear();
        self.unseen = Some(now);
        self.unseens = self.unseens.saturating_add(1);
    }

    /// The person saw the last card, or there is no card left to show.
    pub(crate) fn seen(&mut self) {
        self.unconfirmed = false;
        self.unseen = None;
        self.unseens = 0;
    }
}

/// Whether, at `now`, less than `wait` has passed since `since`. A clock
/// that went back before `since` has waited, so it never holds anything off.
fn waited(now: u64, since: u64, wait: u64) -> bool {
    now >= since && now - since < wait
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::vendor_apps::VendorAppCheckItem;
    use proptest::prelude::*;

    const APPS: [&str; 3] = ["codex", "cursor", "ghostty"];

    /// What one app's lookup found: its status and which release, or nothing installed.
    type Found = Option<(VendorAppCheckStatus, u8)>;
    /// What one check answered: each app's lookup, or the command failing.
    type Answer = Option<Vec<Found>>;

    fn item(name: &str, status: VendorAppCheckStatus, release: Option<&str>) -> VendorAppCheckItem {
        VendorAppCheckItem {
            name: name.into(),
            status,
            release: release.map(str::to_string),
            version: None,
            message: None,
            running: Vec::new(),
        }
    }

    /// What one app's lookup found, as a generator gives it.
    fn found() -> impl Strategy<Value = Found> {
        prop_oneof![
            Just(None),
            (0u8..3).prop_map(|r| Some((VendorAppCheckStatus::Available, r))),
            Just(Some((VendorAppCheckStatus::UpToDate, 0))),
            Just(Some((VendorAppCheckStatus::UpdatesItself, 0))),
            Just(Some((VendorAppCheckStatus::Unreachable, 0))),
            Just(Some((VendorAppCheckStatus::Failed, 0))),
        ]
    }

    fn result(found: &[Found]) -> VendorAppCheckResult {
        VendorAppCheckResult {
            results: APPS
                .iter()
                .zip(found)
                .filter_map(|(name, found)| {
                    let (status, release) = (*found)?;
                    let release = format!("v{release}");
                    let release = (status == VendorAppCheckStatus::Available).then_some(release.as_str());
                    Some(item(name, status, release))
                })
                .collect(),
        }
    }

    /// What happens between two looks at the plan.
    #[derive(Clone, Debug)]
    enum Step {
        /// The clock moves on this far.
        Wait(u64),
        /// The clock moves back this far.
        Back(u64),
        /// The card shown is dropped unseen.
        Unseen,
        /// The person sees the card shown.
        Seen,
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            8 => (0u64..2 * INTERVAL).prop_map(Step::Wait),
            1 => (1u64..INTERVAL).prop_map(Step::Back),
            1 => Just(Step::Unseen),
            1 => Just(Step::Seen),
        ]
    }

    /// What the service did, at what time.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Done {
        Checked {
            at: u64,
            reached: bool,
        },
        Notified {
            at: u64,
            shown: BTreeMap<String, String>,
        },
        /// Nothing more to do for now; `untold` says something is available
        /// that the person was not told of.
        Settled {
            at: u64,
            untold: bool,
        },
        Unseen {
            at: u64,
        },
        Seen,
        /// A check found these apps up to date, updating themselves, or not installed.
        Settles(Vec<&'static str>),
        Back,
    }

    /// Runs the service's loop over `steps`, each check answered in turn by
    /// `answers` (a failed command where an answer is `None`), and says what
    /// it did.
    fn drive(steps: &[Step], answers: &[Answer]) -> (Plan, Vec<Done>) {
        let mut plan = Plan::default();
        let mut now = 1_000_000_000u64;
        let mut answers = answers.iter().cycle();
        let mut done = Vec::new();
        for step in steps {
            for _ in 0..4 {
                match plan.next(now) {
                    Some(Act::Check) => {
                        match answers.next() {
                            Some(Some(found)) => {
                                plan.checked(now, &result(found));
                                if plan.checked == Some(now) {
                                    let settled = APPS
                                        .iter()
                                        .zip(found)
                                        .filter(|(_, found)| {
                                            !matches!(
                                                found,
                                                Some((
                                                    VendorAppCheckStatus::Available
                                                        | VendorAppCheckStatus::Unreachable
                                                        | VendorAppCheckStatus::Failed,
                                                    _
                                                ))
                                            )
                                        })
                                        .map(|(name, _)| *name)
                                        .collect();
                                    done.push(Done::Settles(settled));
                                }
                            }
                            _ => plan.check_failed(now),
                        }
                        done.push(Done::Checked {
                            at: now,
                            reached: plan.checked == Some(now),
                        });
                    }
                    Some(Act::Notify(shown)) => {
                        plan.notified(shown.clone());
                        done.push(Done::Notified { at: now, shown });
                    }
                    None => break,
                }
            }
            done.push(Done::Settled {
                at: now,
                untold: plan.available.iter().any(|(name, release)| !plan.told(name, release)),
            });
            prop_assert_eq_free(plan.next(now), None);
            match step {
                Step::Wait(by) => now += by,
                Step::Back(by) => {
                    now -= by;
                    done.push(Done::Back);
                }
                Step::Unseen => {
                    plan.unseen(now);
                    done.push(Done::Unseen { at: now });
                }
                Step::Seen => {
                    plan.seen();
                    done.push(Done::Seen);
                }
            }
        }
        (plan, done)
    }

    fn prop_assert_eq_free(left: Option<Act>, right: Option<Act>) {
        assert_eq!(left, right, "the service's loop left something to do");
    }

    fn answers() -> impl Strategy<Value = Vec<Answer>> {
        prop::collection::vec(
            prop::option::weighted(0.8, prop::collection::vec(found(), APPS.len())),
            1..6,
        )
    }

    proptest! {
        #[test]
        fn no_check_runs_before_the_last_one_s_wait_unless_the_clock_goes_back(
            steps in prop::collection::vec(step(), 1..40),
            answers in answers(),
        ) {
            let (_, done) = drive(&steps, &answers);
            let mut last: Option<(u64, bool)> = None;
            let (mut failures, mut failed): (u32, Option<u64>) = (0, None);
            for event in &done {
                match event {
                    Done::Back => last = None,
                    Done::Checked { at, reached } => {
                        if let Some((before, before_reached)) = last {
                            let wait = if before_reached {
                                INTERVAL
                            } else {
                                (FIRST_RETRY << (failures - 1).min(20)).min(RETRY)
                            };
                            prop_assert!(at - before >= wait, "checked at {before} then {at}: {done:?}");
                        }
                        if *reached {
                            (failures, failed) = (0, None);
                        } else {
                            let fresh = failed.is_none_or(|f| *at < f || at - f >= 2 * RETRY);
                            failures = if fresh { 1 } else { failures + 1 };
                            failed = Some(*at);
                        }
                        last = Some((*at, *reached));
                    }
                    _ => {}
                }
            }
        }

        #[test]
        fn whenever_the_service_rests_no_check_is_due_by_the_schedule(
            steps in prop::collection::vec(step(), 1..40),
            answers in answers(),
        ) {
            let (_, done) = drive(&steps, &answers);
            let (mut reached, mut failed, mut failures): (Option<u64>, Option<u64>, u32) = (None, None, 0);
            let held = |now: u64, since: Option<u64>, wait: u64| since.is_some_and(|s| now >= s && now - s < wait);
            for event in &done {
                match event {
                    Done::Checked { at, reached: true } => {
                        (reached, failed, failures) = (Some(*at), None, 0);
                    }
                    Done::Checked { at, reached: false } => {
                        let fresh = failed.is_none_or(|f| *at < f || at - f >= 2 * RETRY);
                        failures = if fresh { 1 } else { failures + 1 };
                        failed = Some(*at);
                    }
                    Done::Settled { at, .. } => {
                        let retry = (FIRST_RETRY << (failures.max(1) - 1).min(20)).min(RETRY);
                        let due = !held(*at, failed, retry) && !held(*at, reached, INTERVAL);
                        prop_assert!(!due, "a check was due at {at} and none ran: {done:?}");
                    }
                    _ => {}
                }
            }
        }

        #[test]
        fn each_card_names_a_release_not_told_since_its_app_was_up_to_date_or_a_card_went_unseen(
            steps in prop::collection::vec(step(), 1..40),
            answers in answers(),
        ) {
            let (_, done) = drive(&steps, &answers);
            let mut told: std::collections::BTreeSet<(&str, &str)> = Default::default();
            for event in &done {
                match event {
                    Done::Unseen { .. } => told.clear(),
                    Done::Settles(names) => told.retain(|(name, _)| !names.contains(name)),
                    Done::Notified { shown, .. } => {
                        prop_assert!(!shown.is_empty());
                        let pairs: Vec<(&str, &str)> = shown.iter().map(|(n, r)| (n.as_str(), r.as_str())).collect();
                        prop_assert!(
                            pairs.iter().any(|pair| !told.contains(pair)),
                            "told again of releases already told: {done:?}"
                        );
                        told.extend(pairs);
                    }
                    _ => {}
                }
            }
        }

        #[test]
        fn what_a_check_finds_available_is_told_at_once_unless_a_card_went_unseen_moments_before(
            steps in prop::collection::vec(step(), 1..40),
            answers in answers(),
        ) {
            let (_, done) = drive(&steps, &answers);
            let (mut unseen, mut unseens): (Option<u64>, u32) = (None, 0);
            for event in &done {
                match event {
                    Done::Unseen { at } => {
                        unseen = Some(*at);
                        unseens += 1;
                    }
                    Done::Seen => (unseen, unseens) = (None, 0),
                    Done::Settled { at, untold: true } => {
                        let resend = (RESEND << (unseens.max(1) - 1).min(20)).min(INTERVAL);
                        let quiet = unseen.is_some_and(|u| *at >= u && at - u < resend);
                        prop_assert!(quiet, "a release went untold at {at}: {done:?}");
                    }
                    _ => {}
                }
            }
        }

        #[test]
        fn a_check_that_reached_no_vendor_changes_nothing_known(
            found in prop::collection::vec(found(), APPS.len()),
            now in 0u64..u64::MAX / 2,
        ) {
            let mut plan = Plan::default();
            plan.checked(now, &result(&found));
            let mut failed = plan.clone();
            let all_failed = VendorAppCheckResult {
                results: APPS.iter().map(|name| item(name, VendorAppCheckStatus::Unreachable, None)).collect(),
            };
            failed.checked(now + 1, &all_failed);
            prop_assert_eq!(failed.failed, Some(now + 1));
            prop_assert_eq!(&failed.available, &plan.available);
            prop_assert_eq!(&failed.announced, &plan.announced);
            prop_assert_eq!(failed.checked, plan.checked);
            prop_assert_eq!(failed.next(now + 2), plan.next(now + 2));
        }

        #[test]
        fn what_is_remembered_reads_back_as_it_was(
            steps in prop::collection::vec(step(), 1..20),
            answers in answers(),
        ) {
            let (plan, _) = drive(&steps, &answers);
            let text = serde_json::to_string(&plan).unwrap();
            prop_assert_eq!(serde_json::from_str::<Plan>(&text).unwrap(), plan);
        }
    }

    #[test]
    fn a_first_look_checks_and_an_app_available_is_told_then_not_again() {
        let mut plan = Plan::default();
        assert_eq!(plan.next(100), Some(Act::Check));
        plan.checked(
            100,
            &VendorAppCheckResult {
                results: vec![
                    item("codex", VendorAppCheckStatus::Available, Some("v2")),
                    item("ghostty", VendorAppCheckStatus::UpToDate, Some("v1")),
                    item("claude-code", VendorAppCheckStatus::UpdatesItself, None),
                ],
            },
        );
        let shown = BTreeMap::from([("codex".to_string(), "v2".to_string())]);
        assert_eq!(plan.next(101), Some(Act::Notify(shown.clone())));
        plan.notified(shown);
        assert_eq!(plan.next(102), None);
        assert_eq!(plan.next(100 + INTERVAL), Some(Act::Check));
    }

    #[test]
    fn every_lookup_failing_is_a_failed_check_and_tried_again_after_the_retry() {
        let mut plan = Plan::default();
        plan.checked(
            100,
            &VendorAppCheckResult {
                results: vec![
                    item("codex", VendorAppCheckStatus::Unreachable, None),
                    item("claude-code", VendorAppCheckStatus::UpdatesItself, None),
                ],
            },
        );
        assert_eq!(plan.checked, None);
        assert_eq!(plan.next(100 + FIRST_RETRY - 1), None);
        assert_eq!(plan.next(100 + FIRST_RETRY), Some(Act::Check));
    }

    #[test]
    fn checks_that_reach_no_vendor_wait_1_2_4_and_8_minutes_then_15() {
        let mut plan = Plan::default();
        let mut now = 0;
        for wait in [60, 120, 240, 480, 900, 900] {
            plan.check_failed(now);
            assert_eq!(plan.next(now + wait - 1), None, "after {} failures", plan.failures);
            assert_eq!(
                plan.next(now + wait),
                Some(Act::Check),
                "after {} failures",
                plan.failures
            );
            now += wait;
        }
    }

    #[test]
    fn a_failed_check_long_after_the_last_one_retries_within_a_minute() {
        let mut plan = Plan::default();
        let mut now = 0;
        for _ in 0..6 {
            plan.check_failed(now);
            now += RETRY;
        }
        let woke = now + 8 * 60 * 60;
        plan.check_failed(woke);
        assert_eq!(plan.next(woke + FIRST_RETRY), Some(Act::Check));
    }

    #[test]
    fn a_broken_recipe_beside_an_unreachable_vendor_is_still_a_failed_check() {
        let mut plan = Plan::default();
        plan.checked(
            100,
            &VendorAppCheckResult {
                results: vec![
                    item("custom", VendorAppCheckStatus::Failed, None),
                    item("codex", VendorAppCheckStatus::Unreachable, None),
                ],
            },
        );
        assert_eq!(plan.checked, None);
        assert_eq!(plan.next(100 + FIRST_RETRY), Some(Act::Check));
    }

    #[test]
    fn a_release_that_cannot_be_used_is_no_failed_check() {
        let mut plan = Plan::default();
        plan.checked(
            100,
            &VendorAppCheckResult {
                results: vec![item("cursor", VendorAppCheckStatus::Failed, None)],
            },
        );
        assert_eq!(plan.checked, Some(100));
        assert_eq!(plan.next(100 + RETRY), None);
        assert_eq!(plan.next(100 + INTERVAL), Some(Act::Check));
    }

    #[test]
    fn cards_unseen_in_a_row_wait_longer_each_time_until_one_is_seen() {
        let mut plan = Plan::default();
        plan.checked(
            0,
            &VendorAppCheckResult {
                results: vec![item("codex", VendorAppCheckStatus::Available, Some("v2"))],
            },
        );
        let mut now = 1;
        for wait in [RESEND, 2 * RESEND, 4 * RESEND] {
            let Some(Act::Notify(shown)) = plan.next(now) else {
                panic!("no card at {now}")
            };
            plan.notified(shown);
            plan.unseen(now);
            assert_eq!(plan.next(now + wait - 1), None);
            now += wait;
        }
        plan.seen();
        plan.unseen(now);
        assert_eq!(plan.next(now + RESEND - 1), None);
        assert!(matches!(plan.next(now + RESEND), Some(Act::Notify(_))));
        assert_eq!(backoff(RESEND, INTERVAL, 40), INTERVAL);
    }

    #[test]
    fn a_card_unseen_is_shown_again_after_the_resend_wait() {
        let mut plan = Plan::default();
        plan.checked(
            100,
            &VendorAppCheckResult {
                results: vec![item("codex", VendorAppCheckStatus::Available, Some("v2"))],
            },
        );
        let Some(Act::Notify(shown)) = plan.next(100) else {
            panic!("no card")
        };
        plan.notified(shown.clone());
        plan.unseen(110);
        assert_eq!(plan.next(110 + RESEND - 1), None);
        assert_eq!(plan.next(110 + RESEND), Some(Act::Notify(shown)));
    }

    #[test]
    fn a_clock_set_back_after_a_card_went_unseen_does_not_hold_the_next_one_off() {
        let mut plan = Plan::default();
        plan.checked(
            100 + RESEND * 10,
            &VendorAppCheckResult {
                results: vec![item("codex", VendorAppCheckStatus::Available, Some("v2"))],
            },
        );
        plan.unseen(100 + RESEND * 10);
        assert!(matches!(plan.next(100), Some(Act::Check)));
        plan.checked(
            100,
            &VendorAppCheckResult {
                results: vec![item("codex", VendorAppCheckStatus::Available, Some("v2"))],
            },
        );
        assert!(matches!(plan.next(101), Some(Act::Notify(_))));
    }

    #[test]
    fn a_card_seen_or_nothing_left_to_tell_ends_the_hold_off_and_its_back_off() {
        let codex = |status, release| VendorAppCheckResult {
            results: vec![item("codex", status, release)],
        };
        let mut plan = Plan::default();
        plan.checked(0, &codex(VendorAppCheckStatus::Available, Some("v2")));
        plan.unseen(10);
        plan.unseen(20);
        plan.seen();
        assert!(matches!(plan.next(21), Some(Act::Notify(_))));

        plan.unseen(30);
        plan.unseen(40);
        plan.checked(50, &codex(VendorAppCheckStatus::UpToDate, Some("v2")));
        plan.checked(60, &codex(VendorAppCheckStatus::Available, Some("v3")));
        plan.unseen(70);
        assert_eq!(plan.next(70 + RESEND - 1), None);
        assert!(matches!(plan.next(70 + RESEND), Some(Act::Notify(_))));
    }

    #[test]
    fn a_card_not_known_to_be_seen_when_the_service_restarts_is_told_again() {
        let mut plan = Plan::default();
        plan.checked(
            0,
            &VendorAppCheckResult {
                results: vec![item("codex", VendorAppCheckStatus::Available, Some("v2"))],
            },
        );
        let Some(Act::Notify(shown)) = plan.next(1) else {
            panic!("no card")
        };
        plan.notified(shown.clone());
        let mut kept: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        kept.restarted(100);
        assert_eq!(kept.next(100 + RESEND - 1), None);
        assert_eq!(kept.next(100 + RESEND), Some(Act::Notify(shown.clone())));

        plan.seen();
        let mut kept: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        kept.restarted(100);
        assert_eq!(kept.next(100 + RESEND), None, "a card seen is not sent again");
    }

    #[test]
    fn an_app_updated_and_then_given_a_newer_release_is_told_again() {
        let mut plan = Plan::default();
        let found = |release: Option<&str>| VendorAppCheckResult {
            results: vec![match release {
                Some(release) => item("codex", VendorAppCheckStatus::Available, Some(release)),
                None => item("codex", VendorAppCheckStatus::UpToDate, Some("v2")),
            }],
        };
        plan.checked(0, &found(Some("v2")));
        plan.notified(plan.available.clone());
        plan.checked(INTERVAL, &found(None));
        assert_eq!(plan.next(INTERVAL), None);
        plan.checked(2 * INTERVAL, &found(Some("v3")));
        assert_eq!(
            plan.next(2 * INTERVAL),
            Some(Act::Notify(BTreeMap::from([("codex".to_string(), "v3".to_string())])))
        );
    }
}
