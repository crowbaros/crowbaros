use super::Effect::{self, *};
use super::Event::{self, Called, Checked, Claimed, Intent, Prepared, Receipt, Resume, Start};
use super::Facts::{self, *};
use super::State::{self, *};
use super::{Check, decide};
use proptest::prelude::*;
use proptest::test_runner::{RngSeed, TestRunner};

const ADMISSION: Check = Check {
    generation: 1,
    run: None,
};
const FIRST: Check = Check {
    generation: 2,
    run: Some((2, 7)),
};
const FRESH: Check = Check { generation: 3, ..FIRST };

type Step = (Event, Facts, State, Effect);

fn delivery(recheck: bool) -> Vec<Step> {
    let mut steps = vec![
        (Start(ADMISSION), Current, Checking(ADMISSION), CheckFolder),
        (Checked(ADMISSION), Current, Claiming(ADMISSION), Claim),
        (Claimed(ADMISSION, Some(2)), Current, Unsent(2), StartSession),
    ];
    if recheck {
        steps.extend([
            (Start(FIRST), Current, Checking(FIRST), CheckFolder),
            (Checked(FIRST), Recheck, Unsent(2), Defer(Recheck)),
        ]);
    }
    steps.extend([
        (Start(FRESH), Current, Checking(FRESH), CheckFolder),
        (Checked(FRESH), Current, Preparing(FRESH), Prepare),
        (Prepared(FRESH), Current, Writing(FRESH), SaveIntent),
        (Intent(FRESH), Current, Attempted(FRESH), Send),
        (Called(FRESH), Current, Recording(FRESH), SaveReceipt),
        (Receipt(FRESH, true), Current, Sent, Finish),
    ]);
    steps
}

#[test]
fn early_late_and_duplicate_completions_leave_one_eligible_delivery() {
    let completions = prop::sample::select(vec![
        Checked(ADMISSION),
        Claimed(ADMISSION, Some(2)),
        Event::Stop(1),
        Checked(FIRST),
        Checked(Check {
            run: Some((2, 6)),
            ..FRESH
        }),
        Checked(Check {
            run: Some((1, 7)),
            ..FRESH
        }),
        Checked(FRESH),
        Prepared(FRESH),
        Intent(FIRST),
        Intent(FRESH),
        Called(FRESH),
        Receipt(FRESH, true),
    ]);
    let facts = prop::sample::select(vec![Current, Withdrawn, TimedOut, Paused, Storage]);
    let arrivals = prop::collection::vec((0..=delivery(true).len(), completions, facts), 0..=32);
    let seed = std::env::var("PROPTEST_RNG_SEED").map_or(2248, |s| s.parse::<u64>().unwrap());
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 512,
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: None,
        ..Default::default()
    });
    let result = runner.run(&(any::<bool>(), arrivals), |(recheck, arrivals)| {
        let steps = delivery(recheck);
        let mut trace = Vec::new();
        let mut state = Pending;
        for index in 0..=steps.len() {
            let next = steps.get(index).copied();
            let before = state;
            let unrelated = arrivals.iter().filter_map(|&(at, event, facts)| {
                (at == index && next.is_none_or(|step| step.0 != event)).then_some((event, facts, before, Ignore))
            });
            for (event, facts, expected, effect) in unrelated.chain(next) {
                trace.push((event, facts));
                let observed = decide(state, event, facts);
                if observed != (expected, effect) {
                    return Err(TestCaseError::fail(format!(
                        "{trace:?}\nExpected {expected:?} and {effect:?}, observed {observed:?}"
                    )));
                }
                state = observed.0;
            }
        }
        Ok(())
    });
    if let Err(error) = result {
        panic!(
            "Seed {seed}, minimized trace and first difference\n{error}\nReplay with \
             PROPTEST_RNG_SEED={seed} python3 base/capacity.py run -- python3 .github/workflows/lever_tests.py --reminders"
        );
    }
}

#[test]
fn each_guard_requires_current_evidence_and_preserves_the_reason() {
    for (state, event) in [
        (Checking(ADMISSION), Checked(ADMISSION)),
        (Unsent(2), Resume(2)),
        (Unsent(2), Event::CheckBlocked(2)),
        (Checking(FRESH), Checked(FRESH)),
        (Preparing(FRESH), Prepared(FRESH)),
        (Writing(FRESH), Intent(FRESH)),
    ] {
        let waiting = if state == Checking(ADMISSION) {
            Pending
        } else {
            Unsent(2)
        };
        for cause in [Storage, Paused, Busy, Recheck, Stopping] {
            assert_eq!(decide(state, event, cause), (waiting, Defer(cause)));
        }
        let timeout = if state == Checking(ADMISSION) {
            (Pending, Defer(TimedOut))
        } else {
            (Ended, Refuse(TimedOut))
        };
        assert_eq!(decide(state, event, TimedOut), timeout);
        for cause in [Withdrawn, Missing, Moved] {
            assert_eq!(decide(state, event, cause), (Ended, Refuse(cause)));
        }
        assert_eq!(decide(state, event, Stopped), (Ended, Stop));
    }
}

#[test]
fn stop_and_resume_cannot_erase_dispatch_or_authorize_another_send() {
    for (_, _, state, _) in delivery(true) {
        let unsent = matches!(state, Unsent(2) | Checking(FIRST | FRESH) | Preparing(_) | Writing(_));
        let stop = if unsent { (Ended, Stop) } else { (state, Ignore) };
        assert_eq!(decide(state, Event::Stop(2), Current), stop);
        assert_eq!(decide(state, Event::Stop(1), Current), (state, Ignore));
        let resume = if state == Unsent(2) { StartSession } else { Ignore };
        assert_eq!(decide(state, Resume(2), Current), (state, resume));
    }
    assert_eq!(decide(Ended, Checked(FRESH), Current), (Ended, Ignore));
}

#[test]
fn a_failed_claim_keeps_the_wait_and_a_failed_receipt_retries_only_the_write() {
    assert_eq!(
        decide(Claiming(ADMISSION), Claimed(ADMISSION, None), Storage),
        (Pending, Defer(Storage))
    );
    let (state, effect) = decide(Recording(FRESH), Receipt(FRESH, false), Storage);
    assert_eq!((state, effect), (Recording(FRESH), RetryReceipt));
    assert_eq!(decide(state, Intent(FRESH), Current), (state, Ignore));
    assert_eq!(decide(state, Receipt(FRESH, true), Current), (Sent, Finish));
}
