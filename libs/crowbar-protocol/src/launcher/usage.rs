// SPDX-License-Identifier: MIT

use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::collections::HashSet;

const MAX_ENTRIES: usize = 96;
const MAX_ID_BYTES: usize = 255;
const MAX_TOKEN_BYTES: usize = 48;
const HALF_LIFE_SECONDS: u64 = 7 * 24 * 60 * 60;
const ONE_USE: u32 = 1_000_000;

/// A single short search term, without a scope prefix. Sentences and paths have no token.
pub fn usage_token(query: &str) -> Option<String> {
    let query = query.trim();
    if query.is_empty() || query.len() > MAX_TOKEN_BYTES {
        return None;
    }
    let token = query.to_lowercase();
    (token.len() <= MAX_TOKEN_BYTES && token.chars().all(|c| c.is_alphanumeric() || c == '-')).then_some(token)
}

fn check_key(id: &str, query: Option<&str>) -> Result<(), &'static str> {
    if id.len() > MAX_ID_BYTES || id.trim().is_empty() || id.chars().any(char::is_control) {
        return Err("Invalid launcher item ID");
    }
    if let Some(query) = query
        && usage_token(query).as_deref() != Some(query)
    {
        return Err("Invalid launcher search term");
    }
    Ok(())
}

/// Uses of an item, either across all searches or for one search term.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageEntry {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    pub last_used: u64,
    millionths: u32,
}

impl UsageEntry {
    /// The count halves every seven days. Both times are Unix seconds.
    pub fn weight(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last_used) as f64;
        f64::from(self.millionths) / f64::from(ONE_USE) * (-age / HALF_LIFE_SECONDS as f64).exp2()
    }
}

/// Bounded launcher history, most recently selected first.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LauncherUsage {
    #[serde(deserialize_with = "read_entries")]
    entries: Vec<UsageEntry>,
}

fn read_entries<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<UsageEntry>, D::Error> {
    let entries = Vec::<UsageEntry>::deserialize(deserializer)?;
    if entries.len() > MAX_ENTRIES {
        return Err(D::Error::custom("Too many launcher history entries"));
    }
    let mut seen = HashSet::new();
    for entry in &entries {
        check_key(&entry.id, entry.query.as_deref()).map_err(D::Error::custom)?;
        if entry.millionths < ONE_USE || !seen.insert((&entry.id, &entry.query)) {
            return Err(D::Error::custom("Invalid launcher history entry"));
        }
    }
    Ok(entries)
}

impl LauncherUsage {
    pub fn entries(&self) -> &[UsageEntry] {
        &self.entries
    }

    /// Merge a snapshot taken before this session, keeping session choices first.
    pub fn include_older(&mut self, older: Self) {
        for prior in older.entries {
            if let Some(recent) = self
                .entries
                .iter_mut()
                .find(|e| e.id == prior.id && e.query == prior.query)
            {
                let contribution = (prior.weight(recent.last_used) * f64::from(ONE_USE)).round() as u32;
                recent.millionths = recent.millionths.saturating_add(contribution);
            } else if self.entries.len() < MAX_ENTRIES {
                self.entries.push(prior);
            }
        }
    }

    /// Record a choice at a Unix timestamp, once overall and once for its optional search term.
    pub fn record(&mut self, id: &str, query: Option<&str>, now: u64) -> Result<(), &'static str> {
        check_key(id, query)?;
        for key in query.map(Some).into_iter().chain([None]) {
            let previous = self
                .entries
                .iter()
                .position(|e| e.id == id && e.query.as_deref() == key);
            let weight = previous.map_or(0., |i| self.entries.remove(i).weight(now));
            self.entries.insert(
                0,
                UsageEntry {
                    id: id.to_owned(),
                    query: key.map(str::to_owned),
                    last_used: now,
                    millionths: ((weight * f64::from(ONE_USE)).round() as u32).saturating_add(ONE_USE),
                },
            );
        }
        self.entries.truncate(MAX_ENTRIES);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{MAX_REPLY_BYTES, MAX_SHELL_REQUEST_BYTES, Reply, Request};
    use proptest::prelude::*;
    use serde_json::json;

    proptest! {
        #[test]
        fn decay_is_bounded_and_monotone(last in any::<u64>(), first in any::<u64>(), later in any::<u64>(), count in ONE_USE..=u32::MAX) {
            let entry = UsageEntry { id: "item".into(), query: None, last_used: last, millionths: count };
            let a = entry.weight(first);
            let b = entry.weight(first.saturating_add(later));
            prop_assert!(0. <= b && b <= a && a <= entry.weight(last));
            prop_assert_eq!(entry.weight(0).to_bits(), entry.weight(last).to_bits());
        }

        #[test]
        fn accepted_tokens_are_stable_and_bounded(text in ".{0,60}") {
            if let Some(token) = usage_token(&text) {
                prop_assert!(token.len() <= MAX_TOKEN_BYTES);
                prop_assert_eq!(usage_token(&token), Some(token));
            }
        }
    }

    #[test]
    fn a_snapshot_contributes_decay_even_when_the_session_is_full() {
        let mut earlier = LauncherUsage::default();
        earlier.record("old", None, 0).unwrap();
        earlier.record("shared", Some("prefix"), 0).unwrap();
        let mut recent = LauncherUsage::default();
        for i in 2..MAX_ENTRIES {
            recent.record(&format!("new-{i}"), None, HALF_LIFE_SECONDS).unwrap();
        }
        recent.record("shared", Some("prefix"), HALF_LIFE_SECONDS).unwrap();
        let order = recent.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        recent.include_older(earlier);
        assert_eq!(
            recent.entries.iter().map(|e| &e.id).collect::<Vec<_>>(),
            order.iter().collect::<Vec<_>>()
        );
        assert_eq!(recent.entries.len(), MAX_ENTRIES);
        for entry in &recent.entries[..2] {
            assert_eq!(entry.weight(HALF_LIFE_SECONDS).to_bits(), 1.5_f64.to_bits());
        }
    }

    #[test]
    fn a_choice_counts_once_overall_and_once_for_its_term() {
        let mut history = LauncherUsage::default();
        history.record("one", Some("edit"), 0).unwrap();
        history.record("one", Some("file"), HALF_LIFE_SECONDS).unwrap();
        history.record("one", None, HALF_LIFE_SECONDS).unwrap();
        assert_eq!(history.entries().len(), 3);
        let weights = history
            .entries()
            .iter()
            .map(|entry| (entry.query.as_deref(), entry.weight(HALF_LIFE_SECONDS)))
            .collect::<Vec<_>>();
        assert_eq!(weights, [(None, 2.5), (Some("file"), 1.), (Some("edit"), 0.5)]);
        assert_eq!(usage_token(" Réglages ").as_deref(), Some("réglages"));
        assert_eq!(usage_token("why is my fan loud"), None);
        assert_eq!(usage_token("/tmp/path"), None);
    }

    #[test]
    fn the_largest_escaped_history_fits_one_reply_and_reopens() {
        let mut history = LauncherUsage::default();
        let token = "s".repeat(MAX_TOKEN_BYTES);
        for n in 0..=MAX_ENTRIES {
            let id = format!("{n:03}{}", "\"".repeat(MAX_ID_BYTES - 3));
            let request = Request::RecordLauncherUse {
                id: id.clone(),
                query: Some(token.clone()),
            };
            assert!(serde_json::to_vec(&request).unwrap().len() < MAX_SHELL_REQUEST_BYTES);
            history.record(&id, Some(&token), u64::MAX).unwrap();
        }
        assert_eq!(history.entries().len(), MAX_ENTRIES);
        assert!(history.entries().iter().all(|entry| !entry.id.starts_with("000")));
        let reply = Reply::Accepted(history);
        let bytes = serde_json::to_vec(&reply).unwrap();
        assert!(bytes.len() < MAX_REPLY_BYTES);
        assert_eq!(serde_json::from_slice::<Reply<LauncherUsage>>(&bytes).unwrap(), reply);
    }

    #[test]
    fn invalid_keys_cannot_mutate_or_reenter_history() {
        let mut history = LauncherUsage::default();
        history.record("one", Some("edit"), 2).unwrap();
        let initial = history.clone();
        for (id, query) in [
            ("", None),
            ("  ", None),
            ("id\n", None),
            (&"a".repeat(MAX_ID_BYTES + 1), None),
            ("one", Some("")),
            ("one", Some("UPPER")),
            ("one", Some("two words")),
            ("one", Some(&"a".repeat(MAX_TOKEN_BYTES + 1))),
        ] {
            assert!(history.record(id, query, 3).is_err());
            assert_eq!(history, initial);
            let bad = json!({"entries":[{"id":id,"query":query,"last_used":2,"millionths":ONE_USE}]});
            assert!(serde_json::from_value::<LauncherUsage>(bad).is_err());
        }
        let one = history.entries()[0].clone();
        for entries in [vec![one.clone(); 2], vec![one; MAX_ENTRIES + 1]] {
            assert!(serde_json::from_value::<LauncherUsage>(json!({"entries": entries})).is_err());
        }
    }
}
