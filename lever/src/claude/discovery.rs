use super::protocol::is_valid_uuid;
use super::transcript::{MAX_TRANSCRIPT, Transcript, entries, projects};
use super::{configured_dir, private_account};
use crate::discovery::{Listing, SessionDiscoverer, watch_specs_from_paths};
use crate::harness::{ExternalSession, HarnessConfig};
use crate::keyring::Keyring;
use crowbar_fs::dir_watcher::Target;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(crate) fn discoverer(
    config: &HarnessConfig,
    _keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    if private_account(&sensitive_env) {
        return None;
    }
    Some(Box::new(ClaudeDiscovery {
        root: configured_dir(config).join("projects"),
        extra: config.watch_paths.clone(),
        cache: Mutex::default(),
    }))
}

struct ClaudeDiscovery {
    root: PathBuf,
    extra: Vec<PathBuf>,
    cache: Mutex<HashMap<PathBuf, Cached>>,
}

struct Cached {
    stamp: (u64, u64, u64, i64, i64),
    session: Result<Option<ExternalSession>, ()>,
}

impl ClaudeDiscovery {
    fn session(&self, root: &Path, path: &Path, id: &str) -> Result<Cached, ()> {
        let file = Transcript::open(root, path, MAX_TRANSCRIPT)?;
        let meta = &file.metadata;
        let stamp = (meta.dev(), meta.ino(), meta.len(), meta.ctime(), meta.ctime_nsec());
        if let Some(cached) = self.cache.lock().map_err(|_| ())?.remove(path)
            && stamp == cached.stamp
        {
            return Ok(cached);
        }
        let session = file.main_session(id, |_, _| {});
        Ok(Cached { stamp, session })
    }
}

impl SessionDiscoverer for ClaudeDiscovery {
    fn watch_specs(&self) -> Vec<Target> {
        let root = &self.root;
        let mut targets = watch_specs_from_paths(&self.extra);
        targets.push(Target {
            dir: root.clone(),
            filenames: Vec::new(),
        });
        if let Ok(dirs) = projects(root) {
            targets.extend(dirs.into_iter().map(|dir| Target {
                dir: root.join(dir),
                filenames: Vec::new(),
            }));
        }
        targets
    }

    fn has_store_data(&self) -> bool {
        self.root.symlink_metadata().is_ok_and(|m| m.is_dir())
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        let mut listing = Listing::default();
        let root = &self.root;
        let mut cache = HashMap::new();
        let mut sessions = BTreeMap::new();
        for dir in projects(root).map_err(|_| "Could not list Claude Code projects.")? {
            let Ok(entries) = entries(root, &dir) else {
                listing.unreadable += 1;
                continue;
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    listing.unreadable += 1;
                    continue;
                };
                let Ok(name) = entry.file_name().to_str() else {
                    continue;
                };
                let Some(id) = name.strip_suffix(".jsonl").filter(|s| is_valid_uuid(s)) else {
                    continue;
                };
                let path = dir.join(name);
                let Ok(cached) = self.session(root, &path, id) else {
                    listing.unreadable += 1;
                    continue;
                };
                if let Ok(Some(session)) = &cached.session {
                    sessions
                        .entry(id.to_owned())
                        .and_modify(|entry| {
                            *entry = None;
                            listing.unreadable += 1;
                        })
                        .or_insert_with(|| Some(session.clone()));
                } else if cached.session.is_err() {
                    listing.unreadable += 1;
                }
                cache.insert(path, cached);
            }
        }
        *self
            .cache
            .lock()
            .map_err(|_| "Could not keep the Claude Code session list.")? = cache;
        listing.sessions = sessions.into_values().flatten().collect();
        Ok(listing)
    }
}
