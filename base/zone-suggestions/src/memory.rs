// SPDX-License-Identifier: MIT
//! What the service keeps of the networks it has seen: for each, a hash that
//! names it, its time zone, when a failed lookup may be tried again, and the
//! time zones the person chose to keep there. No address or network name is
//! kept, and no time but that of the next try: while a network has no time
//! zone yet, the last try follows from it. Times are seconds since the Unix
//! epoch.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

/// How long after a network's first failed lookup the next one waits. Each
/// further one waits twice as long, up to [`LAST_RETRY`].
pub(crate) const FIRST_RETRY: u64 = 5 * 60;
pub(crate) const LAST_RETRY: u64 = 24 * 60 * 60;
/// The most networks kept. The one longest unused goes first.
pub(crate) const MAX_NETWORKS: usize = 64;
const MAX_KEPT: usize = 16;

/// How long the `count`th of a run of misses waits: `first`, doubled for each
/// miss before it, and never more than `most`.
pub(crate) fn backoff(first: u64, most: u64, count: u32) -> u64 {
    first
        .saturating_mul(1u64.checked_shl(count.saturating_sub(1)).unwrap_or(u64::MAX))
        .min(most)
}

/// A network, named by a hash of its gateway.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct NetworkId(String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    id: NetworkId,
    zone: Option<String>,
    tries: u32,
    next: u64,
    kept: Vec<String>,
}

/// What is known of a network's time zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Zone(String),
    /// A lookup may start.
    Due,
    /// A lookup may start in this many seconds.
    Later(u64),
}

/// The networks seen, the one used last at the end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Memory {
    salt: String,
    networks: Vec<Seen>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

impl Memory {
    pub(crate) fn new(salt: &[u8]) -> Self {
        Self {
            salt: hex(salt),
            networks: Vec::new(),
        }
    }

    pub(crate) fn is_salted(&self) -> bool {
        !self.salt.is_empty()
    }

    /// The network whose gateway has this address and link address.
    pub(crate) fn name(&self, gateway: [u8; 4], link: &[u8]) -> NetworkId {
        let mut hash = Sha256::new();
        hash.update(self.salt.as_bytes());
        hash.update(gateway);
        hash.update(link);
        NetworkId(hex(&hash.finalize()[..16]))
    }

    fn seen(&self, id: &NetworkId) -> Option<&Seen> {
        self.networks.iter().find(|seen| seen.id == *id)
    }

    fn used(&mut self, id: &NetworkId) -> &mut Seen {
        let seen = match self.networks.iter().position(|seen| seen.id == *id) {
            Some(at) => self.networks.remove(at),
            None => Seen {
                id: id.clone(),
                zone: None,
                tries: 0,
                next: 0,
                kept: Vec::new(),
            },
        };
        if self.networks.len() >= MAX_NETWORKS {
            self.networks.remove(0);
        }
        let last = self.networks.len();
        self.networks.push(seen);
        &mut self.networks[last]
    }

    /// The machine joined this network. One that is known becomes the one used
    /// last.
    pub(crate) fn joined(&mut self, id: &NetworkId) {
        if let Some(at) = self.networks.iter().position(|seen| seen.id == *id) {
            self.networks[at..].rotate_left(1);
        }
    }

    /// What is known at `at`. A wait longer than any this keeps means the
    /// clock was set back, and counts as over.
    pub(crate) fn standing(&self, id: &NetworkId, at: u64) -> Standing {
        match self.seen(id) {
            Some(Seen { zone: Some(zone), .. }) => Standing::Zone(zone.clone()),
            Some(seen) if seen.next > at && seen.next - at <= LAST_RETRY => Standing::Later(seen.next - at),
            _ => Standing::Due,
        }
    }

    /// A lookup starts at `at`. It counts as failed until it is answered, so
    /// one that never ends holds back the next.
    pub(crate) fn asking(&mut self, id: &NetworkId, at: u64) {
        let seen = self.used(id);
        seen.tries = seen.tries.saturating_add(1);
        seen.next = at.saturating_add(backoff(FIRST_RETRY, LAST_RETRY, seen.tries));
    }

    pub(crate) fn found(&mut self, id: &NetworkId, zone: String) {
        let seen = self.used(id);
        seen.zone = Some(zone);
        seen.tries = 0;
        seen.next = 0;
    }

    /// The person keeps the machine's time zone `from` on this network.
    pub(crate) fn keep(&mut self, id: &NetworkId, from: &str) {
        let seen = self.used(id);
        seen.kept.retain(|kept| kept != from);
        if seen.kept.len() >= MAX_KEPT {
            seen.kept.remove(0);
        }
        seen.kept.push(from.to_owned());
    }

    pub(crate) fn is_kept(&self, id: &NetworkId, from: &str) -> bool {
        self.seen(id)
            .is_some_and(|seen| seen.kept.iter().any(|kept| kept == from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_network_is_named_by_its_gateway_and_by_the_machine() {
        let memory = Memory::new(&[1; 16]);
        let here = memory.name([192, 0, 2, 1], &[2, 0, 0, 0, 0, 1]);
        assert_eq!(here, memory.name([192, 0, 2, 1], &[2, 0, 0, 0, 0, 1]));
        for other in [
            memory.name([192, 0, 2, 2], &[2, 0, 0, 0, 0, 1]),
            memory.name([192, 0, 2, 1], &[2, 0, 0, 0, 0, 2]),
            Memory::new(&[2; 16]).name([192, 0, 2, 1], &[2, 0, 0, 0, 0, 1]),
        ] {
            assert_ne!(here, other);
        }
        assert_eq!(here.0.len(), 32);
    }

    #[test]
    fn a_failed_lookup_waits_longer_each_time_up_to_a_day() {
        let mut memory = Memory::new(&[1; 16]);
        let id = memory.name([192, 0, 2, 1], &[1; 6]);
        let mut at = 1_000_000;
        let mut waits = Vec::new();
        for _ in 0..12 {
            assert_eq!(memory.standing(&id, at), Standing::Due);
            memory.asking(&id, at);
            let Standing::Later(wait) = memory.standing(&id, at) else {
                panic!("a lookup may start at once");
            };
            waits.push(wait / 60);
            at += wait;
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 320, 640, 1280, 1440, 1440, 1440]);
        memory.asking(&id, at);
        assert_eq!(
            memory.standing(&id, at - 10 * LAST_RETRY),
            Standing::Due,
            "the clock was set back"
        );
        memory.found(&id, "Europe/Paris".into());
        assert_eq!(memory.standing(&id, 0), Standing::Zone("Europe/Paris".into()));
    }

    proptest! {
        #[test]
        fn what_is_kept_is_bounded_and_the_network_used_last_stays(
            uses in prop::collection::vec((0u8..100, 0u8..40), 1..200),
        ) {
            let mut memory = Memory::new(&[1; 16]);
            for (network, zone) in uses {
                let id = memory.name([192, 0, 2, network], &[1; 6]);
                let zone = format!("Area/City{zone}");
                memory.keep(&id, &zone);
                prop_assert!(memory.is_kept(&id, &zone));
                prop_assert!(memory.networks.len() <= MAX_NETWORKS);
                prop_assert!(memory.networks.iter().all(|seen| seen.kept.len() <= MAX_KEPT));
                prop_assert_eq!(&memory.networks.last().unwrap().id, &id);
            }
            let text = serde_json::to_string(&memory).unwrap();
            prop_assert_eq!(serde_json::from_str::<Memory>(&text).unwrap(), memory);
        }
    }
}
