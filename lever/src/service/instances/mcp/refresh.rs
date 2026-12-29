// SPDX-License-Identifier: MIT

use super::{InstanceCoordinator, ProbeRunner, SharedMcpServer, TryRecvError, start_worker};
use crate::shared_mcp::ToolCache;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::Receiver};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(60);

struct Active {
    stop: Arc<AtomicBool>,
    done: Receiver<()>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(in crate::service::instances) struct Refresh {
    next: Option<Instant>,
    running: Option<Active>,
    cache: ToolCache,
}

impl Refresh {
    pub(in crate::service::instances) fn new(servers: &[SharedMcpServer], path: Option<&std::path::Path>) -> Self {
        Self {
            next: servers
                .iter()
                .any(|server| server.setup.enabled && !server.setup.start_with_session)
                .then(Instant::now),
            running: None,
            cache: ToolCache::for_settings(path),
        }
    }

    pub(in crate::service::instances) fn request(&mut self) {
        if let Some(active) = &self.running {
            active.stop.store(true, Ordering::Release);
        }
        self.next = Some(Instant::now());
    }

    pub(super) fn after_save(&mut self) {
        self.request();
        self.next = Some(Instant::now() + INTERVAL);
    }

    pub(in crate::service::instances) fn wait(&self) -> Option<Duration> {
        if self.running.is_some() {
            return None;
        }
        self.next.map(|time| time.saturating_duration_since(Instant::now()))
    }
}

impl InstanceCoordinator {
    pub(in crate::service) fn mcp_cache(&self) -> ToolCache {
        self.mcp_refresh.cache.clone()
    }

    pub(in crate::service::instances) fn refresh_mcp_tools(&mut self) {
        if let Some(active) = &self.mcp_refresh.running {
            if matches!(active.done.try_recv(), Err(TryRecvError::Empty)) {
                return;
            }
            if !active.stop.load(Ordering::Acquire) && self.mcp_refresh.next.is_some() {
                self.mcp_refresh.next = Some(Instant::now() + INTERVAL);
            }
            self.mcp_refresh.running = None;
        }
        if self.mcp.is_some() || self.mcp_refresh.next.is_none_or(|time| time > Instant::now()) {
            return;
        }
        self.mcp_refresh.next = None;
        let Some(wake) = self.probe_runner.as_ref().map(ProbeRunner::wake_sender) else {
            return;
        };
        if self.settings.path().is_none() {
            return;
        }
        let servers = self.settings().mcp_servers.clone();
        if servers
            .iter()
            .any(|server| server.setup.enabled && !server.setup.start_with_session)
        {
            self.mcp_refresh.next = Some(Instant::now() + INTERVAL);
        }
        if self.settings.error().is_some() || !self.settings.backing_file_unchanged() {
            return;
        }
        let cache = self.mcp_cache();
        let keys = self.keyring();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        if let Ok(done) = start_worker(wake, move || {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            cache.retain(&servers);
            for server in &servers {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                cache.refresh(server, keys.as_ref(), &cancelled);
            }
        }) {
            self.mcp_refresh.running = Some(Active { stop, done });
        }
    }
}
