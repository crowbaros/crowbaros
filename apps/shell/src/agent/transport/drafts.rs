// SPDX-License-Identifier: MIT
use super::{AgentEvent, Sender};
use crate::agent::controller::DraftArchive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

const MAX_DRAFT_BYTES: u64 = 128 * 1024 * 1024;

fn state_path() -> Option<PathBuf> {
    let directory = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let root = directory("XDG_STATE_HOME").or_else(|| directory("HOME").map(|home| home.join(".local/state")))?;
    Some(root.join("crowbaros-shell/drafts-v2.json"))
}

fn load(path: &Path) -> Option<DraftArchive> {
    match crowbar_fs::read_regular_bounded(path, MAX_DRAFT_BYTES) {
        Ok(bytes) => serde_json::from_slice(&bytes).ok().filter(DraftArchive::valid),
        Err(crowbar_fs::ReadError::NotFound(_)) => Some(DraftArchive::default()),
        Err(_) => None,
    }
}

fn save(path: &Path, drafts: &DraftArchive) -> bool {
    let Ok(bytes) = serde_json::to_vec(drafts) else {
        return false;
    };
    bytes.len() as u64 <= MAX_DRAFT_BYTES && crowbar_fs::write_private_atomic(path, &bytes).is_ok()
}

pub(crate) fn random_key() -> Option<u128> {
    let mut bytes = [0; 16];
    let filled = rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty()).ok()?;
    (filled == bytes.len()).then(|| u128::from_le_bytes(bytes))
}

#[derive(Clone)]
pub(super) struct DraftWriter {
    pending: Arc<Mutex<Option<Arc<DraftArchive>>>>,
    wake: mpsc::SyncSender<WriteRequest>,
}

enum WriteRequest {
    Save,
    Flush(mpsc::Sender<()>),
}

impl DraftWriter {
    pub(super) fn start(events: Sender<AgentEvent>) -> (Self, DraftArchive, u128) {
        Self::open(state_path(), random_key(), events)
    }

    fn open(path: Option<PathBuf>, seed: Option<u128>, events: Sender<AgentEvent>) -> (Self, DraftArchive, u128) {
        let drafts = path.as_deref().and_then(load);
        let path = path.filter(|_| drafts.is_some() && seed.is_some());
        let (wake, rx) = mpsc::sync_channel(1);
        let writer = Self {
            pending: Arc::default(),
            wake,
        };
        let pending = writer.pending.clone();
        std::thread::spawn(move || {
            let mut healthy = path.is_some();
            if !healthy {
                let _ = events.send(AgentEvent::DraftStorage {
                    key: None,
                    saved: false,
                });
            }
            while let Ok(request) = rx.recv() {
                let next = pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                if let Some(drafts) = next {
                    let saved = path.as_deref().is_some_and(|path| save(path, &drafts));
                    let key = drafts.key().map(str::to_owned);
                    if healthy != saved || key.is_some() {
                        let _ = events.send(AgentEvent::DraftStorage { key, saved });
                    }
                    for submission in drafts.linked.iter().filter_map(|draft| draft.submitted.as_ref()) {
                        let _ = events.send(AgentEvent::DraftStorage {
                            key: Some(submission.key.clone()),
                            saved,
                        });
                    }
                    healthy = saved;
                }
                if let WriteRequest::Flush(done) = request {
                    let _ = done.send(());
                }
            }
        });
        (writer, drafts.unwrap_or_default(), seed.unwrap_or_default())
    }

    pub(super) fn queue(&self, drafts: Arc<DraftArchive>) {
        *self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(drafts);
        let _ = self.wake.try_send(WriteRequest::Save);
    }

    pub(super) fn flush(&self) {
        let (done, rx) = mpsc::channel();
        if self.wake.send(WriteRequest::Flush(done)).is_ok() {
            let _ = rx.recv();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::controller::{Submission, UnsentThreadDraft};
    use std::os::unix::fs::PermissionsExt;

    fn record(text: &str) -> DraftArchive {
        let id = "draft:1".to_owned();
        DraftArchive {
            last_draft: 1,
            active: Some(id.clone()),
            drafts: vec![UnsentThreadDraft {
                conversation: false,
                side: None,
                project: None,
                effort: None,
                switches: Default::default(),
                mode: None,
                id: id.clone(),
                text: text.to_owned(),
                fallback_title: None,
                inherited_instance: false,
                instance: None,
                model: None,
            }],
            pending: Some(Submission {
                key: Some("a".repeat(32)),
                owner: id,
                text: text.to_owned(),
                quotes: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                secrets: Vec::new(),
                delegate: None,
                goal: None,
            }),
            ..DraftArchive::default()
        }
    }

    #[test]
    fn a_draft_archive_without_navigation_still_restores_its_drafts_and_pending_receipt() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("drafts-v2.json");
        let drafts = record("Keep writing");
        let mut old = serde_json::to_value(&drafts).unwrap();
        old.as_object_mut().unwrap().remove("history");
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(load(&path), Some(drafts));
    }

    #[test]
    fn a_private_durable_marker_is_readable_before_dispatch_and_edits_replace_it_atomically() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("shell/drafts-v2.json");
        let (tx, rx) = crate::channel::channel();
        let (writer, empty, _) = DraftWriter::open(Some(path.clone()), Some(42), tx);
        assert_eq!(empty, DraftArchive::default());
        for text in ["A", "B"] {
            let drafts = record(text);
            writer.queue(Arc::new(drafts.clone()));
            assert_eq!(
                rx.recv_blocking().unwrap(),
                AgentEvent::DraftStorage {
                    key: drafts.key().map(str::to_owned),
                    saved: true
                }
            );
            assert_eq!(load(&path), Some(drafts));
        }
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            path.parent().unwrap().metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn shutdown_waits_for_the_last_coalesced_edit_even_after_the_drawer_closes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("shell/drafts-v2.json");
        let (tx, rx) = crate::channel::channel();
        let (writer, _, _) = DraftWriter::open(Some(path.clone()), Some(42), tx);
        let mut drafts = record("Ready");
        writer.queue(Arc::new(drafts.clone()));
        drop(rx);
        drafts.pending = None;
        for _ in 0..100 {
            drafts.drafts[0].text.push('!');
            writer.queue(Arc::new(drafts.clone()));
        }
        writer.flush();
        assert_eq!(load(&path), Some(drafts));
    }

    #[test]
    fn an_unreadable_or_ambiguous_archive_is_never_replaced_or_used_to_send() {
        let mut duplicate = record("A");
        duplicate.drafts.push(duplicate.drafts[0].clone());
        let mut orphan = record("B");
        orphan.pending.as_mut().unwrap().owner = "draft:2".into();
        let mut out_of_range = record("C");
        out_of_range.last_draft = u64::MAX;
        for bytes in [
            b"{".to_vec(),
            serde_json::to_vec(&duplicate).unwrap(),
            serde_json::to_vec(&orphan).unwrap(),
            serde_json::to_vec(&out_of_range).unwrap(),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("drafts-v2.json");
            std::fs::write(&path, &bytes).unwrap();
            let (tx, rx) = crate::channel::channel();
            let (writer, drafts, _) = DraftWriter::open(Some(path.clone()), Some(1), tx);
            assert_eq!(
                rx.recv_blocking().unwrap(),
                AgentEvent::DraftStorage {
                    key: None,
                    saved: false
                }
            );
            assert_eq!(drafts, DraftArchive::default());
            let edit = record("New");
            writer.queue(Arc::new(edit.clone()));
            assert_eq!(
                rx.recv_blocking().unwrap(),
                AgentEvent::DraftStorage {
                    key: edit.key().map(str::to_owned),
                    saved: false
                }
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }
}
