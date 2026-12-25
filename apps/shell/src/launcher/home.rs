// SPDX-License-Identifier: MIT

use super::{Hit, ItemKind, LauncherItem};
use crate::dock::BASE_PINS;
use crowbar_protocol::launcher::LauncherUsage;
use std::collections::HashMap;

pub(super) const RECENT: usize = 6;

pub(super) fn home(usage: &LauncherUsage, items: &[LauncherItem], pins: &[String], time: u64) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut available = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        if item.kind.waiting() {
            hits.push(Hit {
                index,
                spans: Vec::new(),
            });
        } else {
            available.insert(item.id.as_str(), index);
        }
    }
    let mut recent: Vec<_> = usage
        .entries()
        .iter()
        .filter(|entry| entry.query.is_none())
        .map(|entry| (entry.id.as_str(), entry.weight(time)))
        .collect();
    recent.sort_by(|a, b| b.1.total_cmp(&a.1));
    let fallback = items
        .iter()
        .filter(|item| item.app().is_some())
        .map(|item| item.id.as_str());
    hits.extend(
        recent
            .into_iter()
            .map(|(id, _)| id)
            .chain(pins.iter().map(String::as_str))
            .chain(BASE_PINS)
            .chain(["com.crowbaros.Editor.desktop", "com.crowbaros.Viewer.desktop"])
            .chain(fallback)
            .chain(["crowbaros:screenshot"])
            .filter_map(|id| available.remove(id))
            .take(RECENT)
            .chain(
                items
                    .iter()
                    .position(|item| matches!(item.kind, ItemKind::Applications)),
            )
            .map(|index| Hit {
                index,
                spans: Vec::new(),
            }),
    );
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_uses_decayed_totals_skips_missing_items_and_does_not_repeat_pins() {
        let mut history = LauncherUsage::default();
        let items = ["one", "two", "three", "four"].map(|id| {
            LauncherItem::new(
                id.into(),
                id.into(),
                String::new(),
                "",
                ItemKind::Command(crate::launcher::Command::Screenshot),
            )
        });
        let time = 14 * 86400;
        for _ in 0..3 {
            history.record("one", Some("query"), 0).unwrap();
            history.record("three", None, time).unwrap();
        }
        history.record("two", None, time).unwrap();
        history.record("missing", None, time).unwrap();
        let hits = home(&history, &items, &["one".into(), "four".into()], time);
        assert_eq!(hits.into_iter().map(|hit| hit.index).collect::<Vec<_>>(), [2, 1, 0, 3]);
    }
}
