use super::{Check, Effect, Event, Facts, State, decide};

/// Only a successful intent for the pending operation releases a send,
/// and every such completion releases it. All states, events, facts and
/// u64 identities, with no assumptions, stubs or loop bounds.
#[kani::proof]
fn send_requires_the_matching_successful_write() {
    let state = kani::any();
    let event = kani::any();
    let facts = kani::any();
    let (next, effect) = decide(state, event, facts);
    let ready = matches!((state, event, facts),
        (State::Writing(expected), Event::Intent(saved), Facts::Current) if saved == expected);
    assert_eq!(effect == Effect::Send, ready);
    if ready {
        assert!(matches!(next, State::Attempted(check) if event == Event::Intent(check)));
        assert!(decide(next, event, facts).1 == Effect::Ignore);
    }
}

/// A different check cannot move the waiting state. The matching current
/// check must advance. All u64 turns, slots and generations, both stages
/// and all facts, with no assumptions, stubs or loop bounds.
#[kani::proof]
fn folder_completion_matches_the_entire_check() {
    let wanted: Check = kani::any();
    let answer: Check = kani::any();
    let facts = kani::any();
    let state = State::Checking(wanted);
    let (next, effect) = decide(state, Event::Checked(answer), facts);
    if wanted.generation != answer.generation || wanted.run != answer.run {
        assert!(next == state && effect == Effect::Ignore);
    } else if facts == Facts::Current {
        if wanted.run.is_some() {
            assert!(next == State::Preparing(wanted) && effect == Effect::Prepare);
        } else {
            assert!(next == State::Claiming(wanted) && effect == Effect::Claim);
        }
    }
}
