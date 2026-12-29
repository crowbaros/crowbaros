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
                || self.values.values().any(|secret| name.contains(secret.as_str()))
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
        if !labels.is_empty() {
            self.labels.entry(destination.to_owned()).or_default().extend(labels);
        }
    }
}
