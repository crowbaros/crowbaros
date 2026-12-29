// SPDX-License-Identifier: MIT

use super::{InstanceCoordinator, ProbeRunner, SharedMcpServer, TryRecvError, start_worker};
use crate::shared_mcp::keyring_entry;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::Receiver};

struct Removal {
    cancelled: Arc<AtomicBool>,
    result: Receiver<Vec<String>>,
}

#[derive(Default)]
pub(in crate::service::instances) struct Cleanup {
    waiting: HashSet<String>,
    active: Option<Removal>,
    retry: bool,
}

impl InstanceCoordinator {
    pub(in crate::service::instances) fn retire_mcp_keys(&mut self, previous: &[SharedMcpServer]) {
        let cleanup = &mut self.mcp_cleanup;
        if let Some(active) = &cleanup.active {
            active.cancelled.store(true, Ordering::Release);
        }
        cleanup.waiting.extend(previous.iter().filter_map(keyring_entry));
        for live in self.settings.settings().mcp_servers.iter().filter_map(keyring_entry) {
            cleanup.waiting.remove(&live);
        }
        self.retry_mcp_cleanup();
    }

    pub(in crate::service::instances) fn retry_mcp_cleanup(&mut self) {
        self.mcp_cleanup.retry = true;
        self.collect_mcp_cleanup();
    }

    pub(super) fn collect_mcp_cleanup(&mut self) {
        let cleanup = &mut self.mcp_cleanup;
        if let Some(active) = &cleanup.active {
            match active.result.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(done) if !active.cancelled.load(Ordering::Acquire) => {
                    for entry in done {
                        cleanup.waiting.remove(&entry);
                    }
                }
                _ => {}
            }
            cleanup.active = None;
        }
        if !cleanup.retry || cleanup.waiting.is_empty() {
            return;
        }
        let Some(wake) = self.probe_runner.as_ref().map(ProbeRunner::wake_sender) else {
            return;
        };
        let keyring = Arc::clone(&self.keyring);
        let entries = cleanup.waiting.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        if let Ok(result) = start_worker(wake, move || {
            entries
                .into_iter()
                .take_while(|_| !stop.load(Ordering::Acquire))
                .filter(|entry| keyring.remove_instance(entry).is_ok())
                .collect()
        }) {
            cleanup.active = Some(Removal { cancelled, result });
            cleanup.retry = false;
        }
    }
}
