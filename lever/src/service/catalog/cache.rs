use super::{CatalogState, DirectoryOffers, InstanceCatalog, Log, Service, store_failed};
use crate::store::Store;
use crowbar_protocol::lever::HarnessInstanceConfig;
use sha2::{Digest, Sha256};
use std::sync::Arc;

fn fingerprint(config: &HarnessInstanceConfig, version: Option<&str>) -> Result<[u8; 32], String> {
    let launch = (
        config.kind,
        &config.program,
        &config.args,
        &config.config_dir,
        &config.env,
        &config.sensitive_env,
        config.free_hosted_models,
        version,
    );
    let bytes = serde_json::to_vec(&launch).map_err(|_| "could not identify the harness settings")?;
    Ok(Sha256::digest(bytes).into())
}

impl InstanceCatalog {
    fn save(&self, store: &Store, instance: &str, dir: &str) -> Result<(), String> {
        if self
            .models_refresh_pending
            .iter()
            .any(|scope| scope.as_deref().is_none_or(|target| target == dir))
        {
            return Ok(());
        }
        let (Some(key), Some(offers)) = (self.fingerprint, self.offers.get(dir)) else {
            return Ok(());
        };
        let bytes = serde_json::to_vec(offers.as_ref()).map_err(|_| "could not encode harness catalog")?;
        store.catalogs().save(instance, dir, &key, &bytes)
    }
}

#[derive(Default)]
pub(in super::super) struct Verification {
    pub(in super::super) version_changed: bool,
    pub(in super::super) merged_home: bool,
}

impl CatalogState {
    pub(in super::super) fn restore(store: &Store, settings: Option<&crate::settings::LeverSettings>) -> Self {
        let mut catalog = Self::default();
        let mut removed = std::collections::HashSet::new();
        let _ = store.catalogs().read(|instance, dir, key, bytes| {
            if settings.is_some_and(|s| s.instance(&instance).is_none_or(|c| !c.enabled)) {
                removed.insert(instance);
            } else if let Ok(offers) = serde_json::from_slice::<DirectoryOffers>(bytes) {
                catalog
                    .instance_mut(&instance)
                    .unverified
                    .insert(dir, (key, Arc::new(offers)));
            }
        });
        for id in removed {
            let _ = store.catalogs().forget(&id, None);
        }
        catalog
    }

    pub(in super::super) fn verify(
        &mut self,
        store: &Store,
        config: &HarnessInstanceConfig,
        version: Option<&str>,
    ) -> Result<Verification, String> {
        let instance = config.id.as_str();
        let slot = self.instance_mut(instance);
        if version.is_none() && (crate::factory::describe(config.kind).version_args)(config).is_some() {
            if let Some(key) = slot.fingerprint.take() {
                slot.suspended = Some(key);
                slot.unverified
                    .extend(slot.offers.drain().map(|(dir, offers)| (dir, (key, offers))));
            }
            return Ok(Verification::default());
        }
        let key = fingerprint(config, version)?;
        if slot.fingerprint == Some(key) {
            return Ok(Verification::default());
        }
        let changed = slot.fingerprint.or(slot.suspended).is_some_and(|old| old != key);
        if changed {
            self.clear_instance_catalog(instance);
        }
        let slot = self.instance_mut(instance);
        slot.suspended = None;
        slot.fingerprint = Some(key);
        store.catalogs().retain_version(instance, &key)?;
        let home = super::default_cwd();
        let mut merged_home = false;
        for (dir, live) in &mut slot.offers {
            if let Some((saved, mut older)) = slot.unverified.remove(dir)
                && saved == key
            {
                merged_home |= dir == &home;
                match Arc::make_mut(live) {
                    DirectoryOffers::Models(models) => {
                        if !slot.probed_defaults.contains(dir) {
                            older.carry_default(models);
                        }
                        older.carry_efforts(models, config.models.added.iter().map(|m| &m.id));
                        if models.modes.is_empty()
                            && let Some(previous) = older.models()
                        {
                            models.modes.clone_from(&previous.modes);
                        }
                    }
                    DirectoryOffers::Efforts(levels) => {
                        Arc::make_mut(&mut older).efforts_mut().extend(levels.drain());
                        *live = older;
                    }
                }
            }
        }
        slot.probed_defaults.clear();
        for dir in slot.offers.keys() {
            slot.save(store, instance, dir)?;
        }
        for (dir, (saved, offers)) in std::mem::take(&mut slot.unverified) {
            if saved == key {
                slot.offers.insert(dir, offers);
            }
        }
        Ok(Verification {
            version_changed: changed,
            merged_home,
        })
    }
}

impl Service {
    pub(in super::super) fn forget_catalogs(&mut self, instance: &str, log: &mut Log) {
        self.catalog.clear_instance_catalog(instance);
        if let Err(err) = self.store.catalogs().forget(instance, None) {
            store_failed(log, &err);
        }
    }

    pub(super) fn forget_offers(&mut self, instance: &str, dir: Option<&str>, log: &mut Log) {
        let slot = self.catalog.instance_mut(instance);
        if let Some(dir) = dir {
            slot.offers.remove(dir);
            slot.unverified.remove(dir);
            slot.probed_defaults.remove(dir);
        } else {
            slot.offers.clear();
            slot.unverified.clear();
            slot.probed_defaults.clear();
        }
        if let Err(err) = self.store.catalogs().forget(instance, dir) {
            store_failed(log, &err);
        }
    }

    pub(super) fn save_catalog(&self, instance: &str, dir: &str, log: &mut Log) {
        if let Some(slot) = self.catalog.instance(instance)
            && let Err(err) = slot.save(&self.store, instance, dir)
        {
            store_failed(log, &err);
        }
    }
}

pub(super) enum Query {
    Models { include_hidden: bool },
    Efforts { model: String },
}

pub(super) struct SavedQuery {
    pub(super) peer: u64,
    instance: String,
    dir: String,
    query: Query,
}

impl Service {
    pub(super) fn defer_saved_query(&mut self, peer: u64, instance: &str, dir: &str, query: Query) -> bool {
        if self.instances.checking()
            && self
                .catalog
                .instance(instance)
                .is_some_and(|i| i.unverified.contains_key(dir))
        {
            self.catalog.checking.push(SavedQuery {
                peer,
                instance: instance.to_string(),
                dir: dir.to_string(),
                query,
            });
            return true;
        }
        false
    }

    pub(in super::super) fn answer_saved_queries(&mut self, log: &mut Log, effects: &mut super::Effects) {
        for SavedQuery {
            peer,
            instance,
            dir,
            query,
        } in std::mem::take(&mut self.catalog.checking)
        {
            let outcome = match query {
                Query::Models { include_hidden } => {
                    self.handle_models(peer, Some(&instance), Some(&dir), false, include_hidden, log)
                }
                Query::Efforts { model } => self.handle_efforts(peer, Some(&instance), Some(&dir), &model, log),
            };
            effects.broadcasts.extend(outcome.broadcasts);
            if let Some(message) = outcome.reply {
                effects.replies.push(super::PeerReply {
                    peer_id: peer,
                    message,
                    subscribe: outcome.subscribe,
                });
            }
        }
    }
}
