// SPDX-License-Identifier: MIT

/// A proof is timely within 60 seconds in either direction and its replay
/// entry outlives the last acceptable second. An unrepresentable deadline
/// fails closed. All pairs of u64 Unix timestamps, no assumptions or bounds.
#[kani::proof]
fn replay_covers_the_whole_proof_window() {
    let iat: u64 = kani::any();
    let now: u64 = kani::any();
    let end = super::replay_deadline(iat, now);
    let timely = now.saturating_sub(60) <= iat && iat <= now.saturating_add(60);
    assert_eq!(end.is_some(), timely && iat <= u64::MAX - 61);
    if let Some(deadline) = end {
        assert!(now < deadline);
        assert_eq!(deadline - iat, 61);
    }
}
