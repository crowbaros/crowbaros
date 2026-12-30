use super::super::SendClient;
use super::copies::WaitingRequest;
use super::{
    CatalogSource, CatalogState, DirectoryOffers, Folder, FolderFingerprint, HarnessKey, InstanceCatalog, Log, Offers,
    Service, default_cwd, store_failed,
};
use crate::store::Store;
use crowbar_protocol::lever::{ClientRequest, ErrorCode, HarnessInstanceConfig};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::sync::Arc;

const READS: &str = "models,efforts,switches,modes,forbidden,access_source,requires_mode:v2";

fn fingerprint(config: &HarnessInstanceConfig, version: Option<&str>) -> Result<[u8; 32], String> {
    let launch = (
        READS,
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
    pub(super) fn matching_offers(&self, dir: &str, folders: Option<&[Folder]>) -> Option<&Arc<DirectoryOffers>> {
        let entry = self.offers.get(dir)?;
        let folder = folders.filter(|_| dir != default_cwd()).map(FolderFingerprint::checked);
        entry.is_for(folder).then_some(entry)
    }

    fn select_folder(&mut self, dir: &str, folder: Option<FolderFingerprint>) {
        if self.offers.get(dir).is_some_and(|entry| !entry.is_for(folder)) {
            self.offers.remove(dir);
            self.probed_defaults.remove(dir);
        }
        if self.unverified.get(dir).is_some_and(|(_, entry)| !entry.is_for(folder)) {
            self.unverified.remove(dir);
        }
    }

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
    pub(in super::super) fn forget_instance_offers(&mut self, store: &Store, instance: &str, log: &mut Log) {
        self.clear_instance_catalog(instance);
        if let Err(err) = store.catalogs().forget(instance, None) {
            store_failed(log, &err);
        }
    }

    pub(in super::super) fn forget_session_folder(&mut self, thread: &str) {
        self.session_folders.remove(thread);
    }

    pub(in super::super) fn take_session_folder(&mut self, thread: &str) -> Option<FolderFingerprint> {
        self.session_folders.remove(thread)
    }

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
                && older.folder == live.folder
            {
                merged_home |= dir == &home;
                match &mut Arc::make_mut(live).data {
                    Offers::Models(models) => {
                        if !slot.probed_defaults.contains(dir) {
                            older.carry_default(models);
                        }
                        older.carry_model_choices(models, config.models.added.iter().map(|m| &m.id));
                        if models.modes.is_empty()
                            && models.forbidden.is_empty()
                            && let Some(previous) = older.models()
                        {
                            models.modes.clone_from(&previous.modes);
                            models.forbidden.clone_from(&previous.forbidden);
                            models.access_source = previous.access_source;
                            models.requires_mode = previous.requires_mode;
                        }
                    }
                    Offers::Efforts(levels) => {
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
    pub(in super::super) fn catalog_needs_folder(&self, reserved: &[Folder]) -> bool {
        !reserved.is_empty() || self.has_project_capabilities()
    }

    pub(in super::super) fn uses_unscoped_catalog(&self, instance: &str, dir: &str) -> bool {
        self.catalog
            .instance(instance)
            .is_some_and(|slot| slot.matching_offers(dir, None).is_some())
            && self
                .recorded()
                .reserved_project_folders()
                .is_ok_and(|roots| !self.catalog_needs_folder(&roots))
    }

    pub(in super::super) fn session_catalog_folder(&self, thread: &str) -> Option<FolderFingerprint> {
        self.catalog.session_folders.get(thread).copied()
    }

    fn reuses_session(&self, thread: &str, instance: &str) -> bool {
        self.loading_history(thread)
            || !self.recorded().holds_old_session(thread)
                && !self.harness_would_start(&HarnessKey::Thread(thread.into()), instance)
                && self
                    .thread_harness(thread)
                    .is_some_and(|h| h.session_for_thread(thread).is_some())
    }

    pub(in super::super) fn automatic_folder_matches(
        &self,
        thread: &str,
        instance: &str,
        dir: &str,
        folder: FolderFingerprint,
        queued_folder: Option<FolderFingerprint>,
    ) -> bool {
        if queued_folder.is_some_and(|expected| expected != folder) {
            return false;
        }
        if self.reuses_session(thread, instance) {
            return self.session_catalog_folder(thread) == Some(folder);
        }
        queued_folder.is_some()
            || self
                .catalog
                .instance(instance)
                .and_then(|slot| {
                    slot.offers
                        .get(dir)
                        .or_else(|| slot.unverified.get(dir).map(|(_, entry)| entry))
                })
                .is_none_or(|entry| entry.folder.is_none_or(|saved| saved == folder))
    }

    pub(in super::super) fn select_session_folder(
        &mut self,
        thread: &str,
        instance: &str,
        dir: &str,
        folder: FolderFingerprint,
        log: &mut Log,
    ) -> Result<(), (ErrorCode, String)> {
        if self.reuses_session(thread, instance) {
            match self.session_catalog_folder(thread) {
                Some(saved) if saved != folder => {
                    return Err((
                        ErrorCode::ProjectError,
                        "The working folder changed while the session was open. Restore the folder or start a new thread."
                            .into(),
                    ));
                }
                None => {
                    let key = HarnessKey::Thread(thread.into());
                    if self.slot_has_active_work(&key) {
                        return Err((
                            ErrorCode::Working,
                            "Wait for this session to finish before reopening it in the checked folder.".into(),
                        ));
                    }
                    self.stop_harness_slot(&key, "to reopen the session in the checked folder", log);
                }
                Some(_) => {}
            }
        }
        if self.models_dir(instance, Some(dir)) != default_cwd() && !self.uses_unscoped_catalog(instance, dir) {
            self.select_catalog_folder(instance, dir, folder);
        }
        Ok(())
    }

    pub(in super::super) fn selection_dir(&self, thread: &str, instance: Option<&str>) -> Option<String> {
        let meta = self.recorded().meta(thread).ok()??;
        if meta.working_turn.is_some() || self.thread_busy(thread) {
            return None;
        }
        let instance = instance.unwrap_or(&meta.harness_instance);
        if self.reuses_session(thread, instance) {
            return Some(meta.cwd);
        }
        let dir = self.models_dir(instance, Some(&meta.cwd));
        self.catalog
            .instance(instance)?
            .offers
            .contains_key(&dir)
            .then_some(dir)
    }

    pub(super) fn catalog_source<'a>(
        &mut self,
        instance: &str,
        source: CatalogSource<'a>,
    ) -> Option<(Cow<'a, str>, Option<FolderFingerprint>)> {
        match source {
            CatalogSource::Probe(dir, folder) => {
                self.catalog.instance_mut(instance).select_folder(dir, folder);
                Some((Cow::Borrowed(dir), folder))
            }
            CatalogSource::Session(thread) => {
                let dir = self.thread_models_dir(thread, instance);
                let folder = self
                    .catalog
                    .session_folders
                    .get(thread)
                    .copied()
                    .filter(|_| dir != default_cwd());
                if folder.is_none()
                    && dir != default_cwd()
                    && !self
                        .recorded()
                        .reserved_project_folders()
                        .is_ok_and(|roots| !self.catalog_needs_folder(&roots))
                {
                    return None;
                }
                if let Some(slot) = self.catalog.instance(instance)
                    && (slot.offers.get(&dir).is_some_and(|entry| !entry.is_for(folder))
                        || slot
                            .unverified
                            .get(&dir)
                            .is_some_and(|(_, entry)| !entry.is_for(folder)))
                {
                    return None;
                }
                Some((Cow::Owned(dir), folder))
            }
        }
    }

    pub(in super::super) fn select_catalog_folder(&mut self, instance: &str, dir: &str, folder: FolderFingerprint) {
        if let Some(slot) = self.catalog.by_instance.get_mut(instance) {
            slot.select_folder(dir, Some(folder));
        }
    }

    pub(in super::super) fn take_starting_session_folder(&mut self, thread: &str) -> Option<FolderFingerprint> {
        self.catalog.take_session_folder(thread)
    }

    pub(in super::super) fn note_starting_session_folder(&mut self, thread: &str, folder: Option<FolderFingerprint>) {
        if let Some(folder) = folder
            && self
                .thread_harness(thread)
                .and_then(|h| h.session_for_thread(thread))
                .is_none()
        {
            self.catalog.session_folders.insert(thread.to_owned(), folder);
        }
    }

    pub(in super::super) fn confirm_session_folder(&mut self, thread: &str, folder: FolderFingerprint) {
        self.catalog.session_folders.entry(thread.to_owned()).or_insert(folder);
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

    pub(in super::super) fn checking_saved_catalog(&self, request: &ClientRequest, cwd: Option<&str>) -> bool {
        if !self.instances.checking() {
            return false;
        }
        let folder = cwd.is_some_and(|dir| dir != super::default_cwd());
        let instance = match request {
            ClientRequest::Models {
                instance,
                refresh: false,
                ..
            }
            | ClientRequest::Efforts { instance, .. } => instance,
            ClientRequest::Send {
                thread: None, instance, ..
            } if folder => instance,
            ClientRequest::SetProjectStart(change) if folder => &change.start.instance,
            _ => return false,
        };
        let saved = |id: &str, slot: &InstanceCatalog| slot.unverified.contains_key(&self.models_dir(id, cwd));
        if instance.is_none() && folder {
            return self.catalog.by_instance.iter().any(|(id, slot)| saved(id, slot));
        }
        self.resolve_query_instance(instance.as_deref()).is_ok_and(|inst| {
            self.catalog
                .instance(&inst.id)
                .is_some_and(|slot| saved(&inst.id, slot))
        })
    }

    pub(in super::super) fn wait_for_saved_catalog(&mut self, client: SendClient, request: ClientRequest) {
        self.catalog.checking.push(WaitingRequest {
            client,
            request,
            models: None,
        });
    }

    /// Whether a message or recovery in `scope` waits for the saved catalog.
    pub(in super::super) fn waiting_for_saved_catalog(&self, scope: &crate::store::ArchiveScope) -> bool {
        let affected = |id: &str| scope.threads.iter().any(|thread| thread.id == id);
        self.catalog.checking.iter().any(|waiting| match &waiting.request {
            ClientRequest::RecoverTasks(recovery) => affected(&recovery.thread),
            ClientRequest::Send { thread, project, .. } => {
                thread.as_deref().is_some_and(affected) || project.as_deref() == Some(scope.project.id.as_str())
            }
            _ => false,
        })
    }

    pub(in super::super) fn cancel_saved_starts(&mut self, thread: Option<&str>, group: Option<&str>) {
        let mut stopped = Vec::new();
        self.catalog.checking.retain_mut(|waiting| {
            let message = match &mut waiting.request {
                ClientRequest::Send { draft_key, .. } if thread.is_none() => {
                    super::error_reply(ErrorCode::Refused, "The new thread was stopped before it began.")
                        .for_draft(draft_key.take())
                }
                ClientRequest::RecoverTasks(recovery)
                    if thread.is_none_or(|id| id == recovery.thread) && group.is_none_or(|id| id == recovery.group) =>
                {
                    super::error_reply(ErrorCode::Refused, "The assignments were stopped before recovery.")
                        .for_request(recovery.group.clone())
                }
                _ => return true,
            };
            stopped.push(super::PeerReply {
                peer_id: waiting.client.peer_id,
                message,
                subscribe: None,
            });
            false
        });
        for reply in &stopped {
            self.end_model_reads(reply.peer_id);
        }
        self.reply_later_all(stopped);
    }

    pub(in super::super) fn take_saved_queries(&mut self) -> Vec<(SendClient, ClientRequest)> {
        self.catalog
            .checking
            .extract_if(.., |waiting| waiting.models.is_none())
            .map(|waiting| (waiting.client, waiting.request))
            .collect()
    }
}
