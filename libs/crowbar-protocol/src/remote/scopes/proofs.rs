// SPDX-License-Identifier: MIT

use super::{Scope, Scopes};

/// Contract: A v1 exchange keeps each active scope exactly when both sides
/// specify it, never grants either OS scope, and leaves no unrecognized bits.
/// Domain: Every pair of u8 masks, including noncanonical representations.
/// Assumptions and bounds: None. Full domain.
#[kani::proof]
fn narrowing_preserves_exactly_authorized_v1_scopes() {
    let grant = Scopes(kani::any());
    let request = Scopes(kani::any());
    let issued = grant.narrow(request);
    let both = |scope| grant.contains(scope) && request.contains(scope);
    assert_eq!(issued.contains(Scope::LeverRead), both(Scope::LeverRead));
    assert_eq!(issued.contains(Scope::LeverOperate), both(Scope::LeverOperate));
    assert_eq!(issued.contains(Scope::LeverSecrets), both(Scope::LeverSecrets));
    assert_eq!(issued.contains(Scope::RemoteManage), both(Scope::RemoteManage));
    assert!(!issued.contains(Scope::OsRead));
    assert!(!issued.contains(Scope::OsOperate));
    assert_eq!(issued.0 & 0xf0, 0);
}
