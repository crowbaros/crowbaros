use crate::keyring::{Keyring, KeyringError, ProviderKey, SecretPresence};
use crate::settings::LeverSettings;
use crate::store::Store;
use crate::sys::WakeSender;
use crowbar_protocol::lever::{ProviderConfig, ProviderKeyStatus, SecretValue};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) enum Change {
    Store(SecretValue),
    CheckRemoval,
    Remove,
}

pub(super) enum Stage {
    Stored,
    Checked,
    Removed,
}

#[derive(Clone)]
pub(super) struct Edit {
    pub(super) peer: Option<u64>,
    pub(super) id: String,
    pub(super) before: LeverSettings,
    pub(super) after: Option<LeverSettings>,
    pub(super) message: String,
}

struct Write {
    edit: Edit,
    stage: Stage,
    result: Receiver<Result<(), KeyringError>>,
}

#[derive(Default)]
struct Probe {
    statuses: HashMap<String, ProviderKeyStatus>,
    removed: Vec<String>,
}

#[derive(Default)]
pub(in crate::service::instances) struct ProviderKeys {
    statuses: HashMap<String, ProviderKeyStatus>,
    cleanup: HashSet<String>,
    storage_failed: bool,
    active: Option<Receiver<Probe>>,
    write: Option<Write>,
    stale: bool,
    waiting: Vec<u64>,
}

fn start<T: Send + 'static>(
    wake: WakeSender,
    action: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<Receiver<T>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("lever-provider-keys".into())
        .spawn(move || {
            if let Ok(result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)) {
                let _ = tx.send(result);
            }
            drop(tx);
            wake.wake();
        })?;
    Ok(rx)
}

impl ProviderKeys {
    pub(in crate::service::instances) fn forget(&mut self, peer: u64) {
        self.waiting.retain(|p| *p != peer);
        if let Some(write) = &mut self.write
            && write.edit.peer == Some(peer)
        {
            write.edit.peer = None;
        }
    }

    pub(super) fn restore(&mut self, store: &Store) {
        let Ok(ids) = store.pending_provider_removals() else {
            self.storage_failed = true;
            return;
        };
        self.storage_failed = self
            .cleanup
            .iter()
            .any(|id| !ids.contains(id) && store.mark_provider_removal(id, true).is_err());
        self.cleanup.extend(ids);
    }

    pub(super) fn retry_storage(&mut self, store: &Store) {
        if self.storage_failed {
            self.restore(store);
        }
    }

    pub(in crate::service::instances) fn defer_removal(&mut self, store: &Store, id: String) {
        self.storage_failed |= store.mark_provider_removal(&id, true).is_err();
        self.cleanup.insert(id);
    }

    pub(super) fn cleanup_error(&self) -> Option<String> {
        if self.storage_failed {
            Some("Check Lever’s storage. A pending Provider key removal could not be recorded or read.".into())
        } else if !self.cleanup.is_empty() {
            Some("A Provider key is waiting for removal. Unlock the keyring if it is locked.".into())
        } else {
            None
        }
    }

    pub(in crate::service::instances) fn writing(&self) -> bool {
        self.write.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.active.is_some() || self.writing()
    }

    pub(super) fn wait(&mut self, peer: u64) {
        self.waiting.push(peer);
    }

    pub(super) fn take_waiting(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.waiting)
    }

    pub(super) fn status(&self, provider: &ProviderConfig) -> ProviderKeyStatus {
        if !provider.needs_secret() {
            return ProviderKeyStatus::NotRequired;
        }
        if self.storage_failed || self.cleanup.contains(&provider.id) {
            return ProviderKeyStatus::Locked;
        }
        self.statuses
            .get(&provider.id)
            .copied()
            .unwrap_or(ProviderKeyStatus::Locked)
    }

    pub(super) fn write(
        &mut self,
        wake: WakeSender,
        keyring: Arc<dyn Keyring>,
        edit: Edit,
        change: Change,
    ) -> Result<(), KeyringError> {
        if self.storage_failed {
            return Err(KeyringError::Failed(
                "Check Lever’s storage before changing Provider keys.".into(),
            ));
        }
        if self.cleanup.contains(&edit.id) {
            return Err(KeyringError::Locked(
                "Lever is still removing the previous Provider key. Check that the keyring is unlocked.".into(),
            ));
        }
        let id = edit.id.clone();
        let (stage, result) = match change {
            Change::Store(value) => {
                let key = edit
                    .after
                    .as_ref()
                    .unwrap_or(&edit.before)
                    .provider(&id)
                    .and_then(ProviderKey::for_provider)
                    .ok_or_else(|| KeyringError::Failed("This Provider has no key name.".into()))?;
                (
                    Stage::Stored,
                    start(wake, move || keyring.set_provider_secret(&key, &value)),
                )
            }
            Change::CheckRemoval => {
                let key = edit.before.provider(&id).and_then(ProviderKey::for_provider);
                (
                    Stage::Checked,
                    start(wake, move || {
                        match key.map(|key| keyring.provider_secret_status(&key)) {
                            Some(SecretPresence::Locked(detail)) => Err(KeyringError::Locked(detail)),
                            _ => Ok(()),
                        }
                    }),
                )
            }
            Change::Remove => (
                Stage::Removed,
                start(wake, move || keyring.remove_provider_secrets(&id)),
            ),
        };
        let result = result.map_err(|_| KeyringError::Failed("Could not start the Provider keyring worker.".into()))?;
        self.write = Some(Write { edit, stage, result });
        Ok(())
    }

    pub(super) fn take_write(&mut self) -> Option<(Edit, Stage, Result<(), KeyringError>)> {
        let result = match self.write.as_ref()?.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(KeyringError::Failed("The Provider keyring worker stopped.".into())),
        };
        let write = self.write.take()?;
        Some((write.edit, write.stage, result))
    }

    pub(in crate::service::instances) fn refresh(
        &mut self,
        wake: Option<WakeSender>,
        keyring: Arc<dyn Keyring>,
        providers: &[ProviderConfig],
    ) {
        self.statuses.clear();
        if self.busy() {
            self.stale = true;
            return;
        }
        self.stale = false;
        let Some(wake) = wake else { return };
        let keys: Vec<_> = providers.iter().filter_map(ProviderKey::for_provider).collect();
        if keys.is_empty() && self.cleanup.is_empty() {
            return;
        }
        let cleanup = self.cleanup.clone();
        self.active = start(wake, move || {
            let mut probe = Probe::default();
            for id in cleanup {
                if keyring.remove_provider_secrets(&id).is_ok() {
                    probe.removed.push(id);
                }
            }
            for key in keys {
                let status = match keyring.provider_secret_status(&key) {
                    SecretPresence::Set => ProviderKeyStatus::Set,
                    SecretPresence::NotSet => ProviderKeyStatus::NotSet,
                    SecretPresence::Locked(_) => ProviderKeyStatus::Locked,
                };
                probe.statuses.insert(key.id, status);
            }
            probe
        })
        .ok();
    }

    pub(super) fn collect(&mut self, store: &Store) -> bool {
        let Some(active) = &self.active else { return false };
        let probe = match active.try_recv() {
            Ok(probe) => probe,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Probe::default(),
        };
        self.active = None;
        for id in probe.removed {
            if store.mark_provider_removal(&id, false).is_ok() {
                self.cleanup.remove(&id);
            } else {
                self.storage_failed = true;
            }
        }
        if !self.stale {
            self.statuses = probe.statuses;
        }
        self.stale && !self.writing()
    }
}
