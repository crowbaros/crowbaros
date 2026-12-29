// SPDX-License-Identifier: MIT
use crate::agent::controller::{SecretLabel, StagedSecret};
use crowbar_protocol::lever::{MAX_SECRET_FIELDS, SecretValue, valid_attached_secret_name, valid_secret_field};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Default)]
pub(in crate::agent::controller) struct AttachedSecrets {
    pub(super) labels: HashMap<String, Vec<SecretLabel>>,
    pub(super) last_id: u64,
    values: HashMap<u64, SecretValue>,
}

impl AttachedSecrets {
    fn labels(&self, key: &str) -> &[SecretLabel] {
        self.labels.get(key).map_or(&[], Vec::as_slice)
    }

    fn values_for(&self, key: &str) -> impl Iterator<Item = &str> {
        self.labels(key)
            .iter()
            .filter_map(|label| self.values.get(&label.id))
            .map(SecretValue::as_str)
    }

    pub(in crate::agent::controller) fn contains_value(&self, key: &str, text: &str) -> bool {
        self.values_for(key).any(|value| text.contains(value))
    }

    pub(in crate::agent::controller) fn undo_private_edit(
        &self,
        key: &str,
        previous: &str,
        edit: &str,
    ) -> Option<String> {
        let value = self
            .values_for(key)
            .filter(|value| edit.contains(value))
            .max_by_key(|value| value.len())?;
        let (before, after) = edit.split_once(value)?;
        if previous
            .strip_prefix(before)
            .and_then(|tail| tail.strip_suffix(after))
            .is_some_and(|prefix| value.starts_with(prefix))
        {
            let restored = [before, after].concat();
            if !self.contains_value(key, &restored) {
                return Some(restored);
            }
        }
        Some(previous.to_owned())
    }

    pub(in crate::agent::controller) fn check(
        &self,
        key: &str,
        text: &str,
        values: &BTreeMap<String, SecretValue>,
    ) -> Result<(), &'static str> {
        let existing = self.labels(key);
        let added = values
            .keys()
            .filter(|name| !existing.iter().any(|s| &s.name == *name))
            .count();
        if values.is_empty()
            || existing.len() + added > MAX_SECRET_FIELDS
            || self.last_id >= u64::MAX - values.len() as u64
        {
            return Err("Attach up to eight secrets per message.");
        }
        for (name, value) in values {
            if !valid_attached_secret_name(name) || crate::agent::private_paste::contains_key(name) {
                return Err("Use a short public name with letters, numbers, spaces, dots, hyphens or underscores.");
            }
            if value.as_str().is_empty() || !valid_secret_field(value.as_str()) {
                return Err("Enter a single line of up to 8192 bytes.");
            }
            if existing
                .iter()
                .any(|s| &s.name == name && self.values.contains_key(&s.id))
            {
                return Err("That name is in use. Choose another name or remove the secret first.");
            }
            if text.contains(value.as_str())
                || values.keys().any(|label| label.contains(value.as_str()))
                || existing.iter().any(|s| s.name.contains(value.as_str()))
                || self.values.values().any(|staged| name.contains(staged.as_str()))
            {
                return Err("Keep the value out of public names and the message.");
            }
        }
        Ok(())
    }

    pub(in crate::agent::controller) fn current(&self, key: &str) -> Vec<StagedSecret> {
        self.labels(key)
            .iter()
            .map(|s| StagedSecret {
                id: s.id,
                name: s.name.clone(),
                missing: !self.values.contains_key(&s.id),
            })
            .collect()
    }

    pub(super) fn stage(&mut self, key: String, values: BTreeMap<String, SecretValue>) {
        let labels = self.labels.entry(key).or_default();
        for (name, value) in values {
            labels.retain(|label| label.name != name);
            self.last_id += 1;
            labels.push(SecretLabel { id: self.last_id, name });
            self.values.insert(self.last_id, value);
        }
    }

    pub(super) fn remove(&mut self, key: &str, id: u64) -> bool {
        let Some(labels) = self.labels.get_mut(key) else {
            return false;
        };
        let Some(index) = labels.iter().position(|s| s.id == id) else {
            return false;
        };
        labels.remove(index);
        self.values.remove(&id);
        if labels.is_empty() {
            self.labels.remove(key);
        }
        true
    }

    pub(super) fn clear(&mut self, owner: Option<&str>) {
        match owner {
            None => self.values.clear(),
            Some(key) => {
                for label in self.labels.get(key).into_iter().flatten() {
                    self.values.remove(&label.id);
                }
            }
        }
    }

    pub(super) fn missing(&self, ids: &[u64]) -> bool {
        ids.iter().any(|id| !self.values.contains_key(id))
    }

    pub(in crate::agent::controller) fn for_send(
        &self,
        labels: &[StagedSecret],
    ) -> Option<BTreeMap<String, SecretValue>> {
        labels
            .iter()
            .map(|s| Some((s.name.clone(), self.values.get(&s.id)?.clone())))
            .collect()
    }

    pub(super) fn acknowledge(&mut self, owner: &str, destination: &str, sent: &[u64]) {
        let Some(mut labels) = self.labels.remove(owner) else {
            return;
        };
        for id in sent {
            self.values.remove(id);
        }
        labels.retain(|s| !sent.contains(&s.id));
        if labels.is_empty() {
            return;
        }
        let target = self.labels.entry(destination.to_owned()).or_default();
        for mut label in labels {
            if let Some(i) = target.iter().position(|other| other.name == label.name) {
                if !self.values.contains_key(&label.id) {
                    continue;
                }
                if !self.values.contains_key(&target[i].id) {
                    target[i] = label;
                    continue;
                }
                label.name = crate::agent::private_paste::available_name(&label.name, |name| {
                    target.iter().any(|other| other.name == name)
                });
            }
            target.push(label);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn completing_a_value_removes_its_typed_prefix_and_keeps_the_surrounding_text(
            before in "[a-zé ]{0,14}",
            after in "[a-zé ]{0,14}",
            value in "[A-ZΛ]{2,24}",
        ) {
            let mut state = AttachedSecrets::default();
            state.stage("draft:1".into(), [("Example".into(), SecretValue::new(&value))].into());
            let edit = format!("{before}{value}{after}");
            let public = format!("{before}{after}");
            for (i, _) in value.char_indices() {
                let previous = format!("{before}{}{after}", &value[..i]);
                prop_assert!(state.undo_private_edit("draft:1", &public, &previous).is_none());
                prop_assert!(state.undo_private_edit("draft:2", &previous, &edit).is_none());
                let restored = state.undo_private_edit("draft:1", &previous, &edit);
                prop_assert_eq!(restored.as_ref(), Some(&public));
            }
        }

        #[test]
        fn a_late_receipt_keeps_each_unsent_value_once_under_a_distinct_name(
            name in "[A-Z][A-Z0-9_]{0,63}",
            owner_ready in any::<bool>(),
            thread_ready in any::<bool>(),
        ) {
            let mut state = AttachedSecrets::default();
            state.stage("draft:1".into(), [("Sent".into(), SecretValue::new("sent-example"))].into());
            state.stage("draft:1".into(), [(name.clone(), SecretValue::new("first-example"))].into());
            state.stage("t-1".into(), [(name.clone(), SecretValue::new("second-example"))].into());
            if !owner_ready {
                state.clear(Some("draft:1"));
            }
            if !thread_ready {
                state.clear(Some("t-1"));
            }
            state.acknowledge("draft:1", "t-1", &[1]);
            let labels = state.current("t-1");
            prop_assert!(state.current("draft:1").is_empty());
            prop_assert_eq!(labels.len(), 1 + usize::from(owner_ready && thread_ready));
            prop_assert_eq!(&labels[0].name, &name);
            prop_assert!(labels.iter().all(|s| valid_attached_secret_name(&s.name)));
            let mut actual = state.values.values().map(SecretValue::as_str).collect::<Vec<_>>();
            actual.sort_unstable();
            let expected: Vec<_> = [owner_ready.then_some("first-example"), thread_ready.then_some("second-example")]
                .into_iter().flatten().collect();
            prop_assert_eq!(actual, expected);
            if owner_ready || thread_ready {
                prop_assert_eq!(state.for_send(&labels).unwrap().len(), labels.len());
            } else {
                prop_assert!(state.for_send(&labels).is_none());
            }
        }
    }
}
