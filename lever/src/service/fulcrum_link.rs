//! Lever's persistent Wayland connection to Fulcrum and the reconnect
//! generation tracked beside it.

use crate::fulcrum::{self, DesktopContext};
use crate::wayland::{FulcrumWaylandManager, Output, TreeBridgeEvent};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::task::Poll;
use std::time::Duration;

/// Owns Lever's persistent Wayland connection to Fulcrum and the reconnect
/// generation last observed by the service.
pub(super) struct FulcrumLink {
    manager: Option<FulcrumWaylandManager>,
    generation: u64,
    #[cfg(any(test, feature = "test-support"))]
    allowance_timeout_for_test: Option<Duration>,
}

impl FulcrumLink {
    pub(super) fn new(socket: Option<PathBuf>) -> Self {
        let mut generation = 0;
        let manager = socket.map(|path| {
            let mut mgr = FulcrumWaylandManager::new(path);
            mgr.try_connect(fulcrum::SNAPSHOT_TIMEOUT);
            generation = mgr.reconnect_generation();
            mgr
        });
        Self {
            manager,
            generation,
            #[cfg(any(test, feature = "test-support"))]
            allowance_timeout_for_test: None,
        }
    }

    pub(super) fn is_configured(&self) -> bool {
        self.manager.is_some()
    }

    pub(super) fn fd(&self) -> Option<RawFd> {
        self.manager.as_ref().and_then(FulcrumWaylandManager::raw_fd)
    }

    pub(super) fn wants_write(&mut self) -> bool {
        self.manager.as_mut().is_some_and(FulcrumWaylandManager::wants_write)
    }

    pub(super) fn waiting_on_person(&self, thread: &str) -> bool {
        self.manager.as_ref().is_some_and(|mgr| mgr.waiting_on_person(thread))
    }

    pub(super) fn is_desktop_locked(&self) -> bool {
        self.manager
            .as_ref()
            .and_then(FulcrumWaylandManager::is_desktop_locked)
            .unwrap_or(false)
    }

    /// Reports whether Fulcrum's Wayland connection reconnected since the last
    /// check, advancing the recorded generation when it did.
    pub(super) fn take_reconnected(&mut self) -> bool {
        let Some(gen_now) = self.manager.as_ref().map(FulcrumWaylandManager::reconnect_generation) else {
            return false;
        };
        if gen_now != self.generation {
            self.generation = gen_now;
            return true;
        }
        false
    }

    pub(super) fn drain_events(&mut self) {
        if let Some(mgr) = self.manager.as_mut() {
            mgr.drain_events();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_allowance_timeout_for_test(&mut self, timeout: Duration) {
        self.allowance_timeout_for_test = Some(timeout);
    }

    pub(super) fn check_allowances(
        &mut self,
        caller: &str,
        target: &str,
        alias: Option<String>,
    ) -> Option<crate::wayland::AllowanceCheck> {
        let timeout = fulcrum::SNAPSHOT_TIMEOUT;
        #[cfg(any(test, feature = "test-support"))]
        let timeout = self.allowance_timeout_for_test.unwrap_or(timeout);
        self.manager.as_mut()?.check_allowances(caller, target, alias, timeout)
    }

    pub(super) fn allowance_wait(&self, check: &crate::wayland::AllowanceCheck) -> Duration {
        self.manager.as_ref().map_or_default(|mgr| mgr.allowance_wait(check))
    }

    pub(super) fn poll_allowances(&mut self, check: &crate::wayland::AllowanceCheck) -> Poll<bool> {
        self.manager
            .as_mut()
            .map_or(Poll::Ready(false), |mgr| mgr.poll_allowances(check))
    }

    pub(super) fn cancel_allowances(&mut self, check: crate::wayland::AllowanceCheck) {
        if let Some(mgr) = self.manager.as_mut() {
            mgr.cancel_allowances(check);
        }
    }

    pub(super) fn fetch_snapshot(&mut self, timeout: Duration) -> Option<DesktopContext> {
        self.manager.as_mut().and_then(|mgr| mgr.fetch_snapshot(timeout))
    }

    pub(super) fn reconnect_if_needed(&mut self, timeout: Duration, interval: Duration, force: bool) {
        if let Some(mgr) = self.manager.as_mut() {
            mgr.reconnect_if_needed(timeout, interval, force);
        }
    }

    pub(super) fn next_reconnect_wait(&self, interval: Duration) -> Option<Duration> {
        self.manager.as_ref().and_then(|mgr| mgr.next_reconnect_wait(interval))
    }

    pub(super) fn thread_socket_path(&self, thread_id: &str) -> Option<PathBuf> {
        self.manager.as_ref().and_then(|mgr| mgr.thread_socket_path(thread_id))
    }

    pub(super) fn poll_thread_socket(&mut self, thread_id: &str) -> Poll<Result<Option<PathBuf>, String>> {
        let Some(mgr) = self.manager.as_mut() else {
            return Poll::Ready(Ok(None));
        };
        mgr.poll_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT)
            .map_ok(Some)
    }

    pub(super) fn socket_wait(&self, thread_id: &str) -> Duration {
        self.manager.as_ref().map_or_default(|mgr| mgr.socket_wait(thread_id))
    }

    pub(super) fn cancel_socket_request(&mut self, thread_id: &str) {
        if let Some(mgr) = self.manager.as_mut() {
            mgr.cancel_socket_request(thread_id);
        }
    }

    pub(super) fn ensure_thread_socket(
        &mut self,
        thread_id: &str,
        timeout: Duration,
    ) -> Option<Result<PathBuf, String>> {
        self.manager
            .as_mut()
            .map(|mgr| mgr.ensure_thread_socket(thread_id, timeout))
    }

    pub(super) fn create_ephemeral_socket(
        &mut self,
        key: &str,
        timeout: Duration,
    ) -> Option<Result<(u32, PathBuf), String>> {
        self.manager
            .as_mut()
            .map(|mgr| mgr.create_ephemeral_socket(key, timeout))
    }

    pub(super) fn create_generation_scoped_ephemeral_socket(
        &mut self,
        key: &str,
        timeout: Duration,
    ) -> Option<Result<(u64, u32, PathBuf), String>> {
        self.manager.as_mut().map(|mgr| {
            let (id, path) = mgr.create_ephemeral_socket(key, timeout)?;
            Ok((mgr.reconnect_generation(), id, path))
        })
    }

    pub(super) fn destroy_ephemeral_socket(&mut self, id: u32) {
        if let Some(mgr) = self.manager.as_mut() {
            mgr.destroy_ephemeral_socket(id);
        }
    }

    pub(super) fn destroy_ephemeral_socket_for_generation(&mut self, generation: u64, id: u32) {
        if let Some(mgr) = self.manager.as_mut()
            && mgr.reconnect_generation() == generation
        {
            mgr.destroy_ephemeral_socket(id);
        }
    }

    pub(super) fn end_turn(&mut self, thread_id: &str, alias: Option<&str>, timeout: Duration) -> bool {
        let Some(mgr) = self.manager.as_mut() else {
            return true;
        };
        let mut ok = mgr.end_turn(thread_id, timeout);
        if let Some(alias) = alias {
            ok &= mgr.end_turn(alias, timeout);
        }
        ok
    }

    pub(super) fn revoke_thread_shares(&mut self, thread_id: &str, timeout: Duration) {
        if let Some(mgr) = self.manager.as_mut() {
            mgr.revoke_thread_shares(thread_id, timeout);
        }
    }

    pub(super) fn revoke_and_destroy_thread_socket(
        &mut self,
        thread_id: &str,
        alias: Option<&str>,
        timeout: Duration,
    ) -> Option<PathBuf> {
        let mgr = self.manager.as_mut()?;
        mgr.revoke_thread_shares(thread_id, timeout);
        if let Some(alias) = alias {
            mgr.revoke_thread_shares(alias, timeout);
        }
        mgr.destroy_thread_socket(thread_id)
    }

    pub(super) fn take_tree_events(&mut self) -> Vec<TreeBridgeEvent> {
        self.manager
            .as_mut()
            .map_or_default(FulcrumWaylandManager::take_tree_events)
    }

    pub(super) fn send_tree_output(&mut self, output: &Output, timeout: Duration) -> Result<(), String> {
        let Some(mgr) = self.manager.as_mut() else {
            return Ok(());
        };
        mgr.send_tree_output(output, timeout)
    }

    pub(super) fn shutdown(&mut self) {
        if let Some(mut mgr) = self.manager.take() {
            mgr.shutdown();
        }
    }
}
