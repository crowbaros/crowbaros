//! Lever's persistent Wayland connection to Fulcrum and the reconnect
//! generation tracked beside it.

use super::closing::{Begun, Closings, End, Open};
use super::idle_windows::{IdleWindows, Windows};
use crate::fulcrum::{self, DesktopContext, DesktopWindow};
use crate::wayland::{FulcrumWaylandManager, Output, TreeBridgeEvent};
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::task::Poll;
use std::time::{Duration, Instant};

#[derive(PartialEq, Eq)]
pub(super) struct ThreadDisplay {
    pub(super) path: PathBuf,
    connection: u64,
}

fn ask_to_close(manager: &mut FulcrumWaylandManager, windows: &[DesktopWindow]) -> bool {
    let mut of_threads: BTreeMap<&str, Vec<DesktopWindow>> = BTreeMap::new();
    for window in windows {
        let thread = window.thread.as_deref().unwrap_or_default();
        of_threads.entry(thread).or_default().push(window.clone());
    }
    of_threads
        .iter()
        .all(|(thread, windows)| manager.close_windows(thread, windows))
}

/// Owns Lever's persistent Wayland connection to Fulcrum and the reconnect
/// generation last observed by the service.
pub(super) struct FulcrumLink {
    manager: Option<FulcrumWaylandManager>,
    generation: u64,
    idle_windows: IdleWindows,
    closings: Closings,
    #[cfg(any(test, feature = "test-support"))]
    patience: Duration,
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
            idle_windows: IdleWindows::default(),
            closings: Closings::default(),
            #[cfg(any(test, feature = "test-support"))]
            patience: Duration::ZERO,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_patience(&mut self, patience: Duration) {
        self.patience = patience;
    }

    #[cfg(any(test, feature = "test-support"))]
    fn limit(&self, timeout: Duration) -> Duration {
        timeout.max(self.patience)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn limit(&self, timeout: Duration) -> Duration {
        timeout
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

    pub(super) fn asking_threads(&self) -> Vec<String> {
        self.manager
            .iter()
            .flat_map(FulcrumWaylandManager::asking_threads)
            .map(str::to_owned)
            .collect()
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

    pub(super) fn check_allowances(
        &mut self,
        caller: &str,
        target: &str,
        alias: Option<String>,
    ) -> Option<crate::wayland::AllowanceCheck> {
        let timeout = self.limit(fulcrum::SNAPSHOT_TIMEOUT);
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
        let timeout = self.limit(timeout);
        self.manager.as_mut().and_then(|mgr| mgr.fetch_snapshot(timeout))
    }

    pub(super) fn reconnect_if_needed(&mut self, timeout: Duration, interval: Duration, force: bool) {
        let timeout = self.limit(timeout);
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

    pub(super) fn thread_display(&self, thread: &str) -> Option<ThreadDisplay> {
        let manager = self.manager.as_ref()?;
        Some(ThreadDisplay {
            path: manager.thread_socket_path(thread)?,
            connection: manager.reconnect_generation(),
        })
    }

    pub(super) fn poll_thread_socket(&mut self, thread_id: &str) -> Poll<Result<Option<PathBuf>, String>> {
        let timeout = self.limit(fulcrum::SNAPSHOT_TIMEOUT);
        let Some(mgr) = self.manager.as_mut() else {
            return Poll::Ready(Ok(None));
        };
        mgr.poll_thread_socket(thread_id, timeout).map_ok(Some)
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
        let timeout = self.limit(timeout);
        self.manager
            .as_mut()
            .map(|mgr| mgr.ensure_thread_socket(thread_id, timeout))
    }

    pub(super) fn create_ephemeral_socket(
        &mut self,
        key: &str,
        timeout: Duration,
    ) -> Option<Result<(u32, PathBuf), String>> {
        let timeout = self.limit(timeout);
        self.manager
            .as_mut()
            .map(|mgr| mgr.create_ephemeral_socket(key, timeout))
    }

    pub(super) fn create_generation_scoped_ephemeral_socket(
        &mut self,
        key: &str,
        timeout: Duration,
    ) -> Option<Result<(u64, u32, PathBuf), String>> {
        let timeout = self.limit(timeout);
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
        self.idle_windows.forget(thread_id);
        let mgr = self.manager.as_mut()?;
        mgr.revoke_thread_shares(thread_id, timeout);
        if let Some(alias) = alias {
            mgr.revoke_thread_shares(alias, timeout);
        }
        mgr.destroy_thread_socket(thread_id)
    }

    /// Every thread with a window in its Agent's workspace that the person is
    /// not looking at.
    pub(super) fn threads_with_unseen_windows(&self) -> BTreeSet<String> {
        self.manager
            .iter()
            .flat_map(FulcrumWaylandManager::unseen_windows)
            .filter_map(|window| window.thread.clone())
            .collect()
    }

    /// The threads whose windows are due to be asked to close, given which
    /// threads keep theirs and the turn each working thread is in.
    pub(super) fn idle_windows_due(&mut self, busy: &BTreeSet<String>, in_turn: &BTreeMap<String, u64>) -> Vec<String> {
        let now = Instant::now();
        let looked_at = self
            .manager
            .as_mut()
            .map_or_default(FulcrumWaylandManager::take_looked_at);
        let manager = self.manager.as_ref();
        let unseen: Vec<DesktopWindow> = manager.iter().flat_map(|mgr| mgr.unseen_windows()).cloned().collect();
        let open = manager.and_then(FulcrumWaylandManager::open_windows);
        let windows = manager.zip(open.as_ref()).map(|(mgr, open)| Windows {
            connection: mgr.reconnect_generation(),
            unseen: &unseen,
            open,
            looked_at: &looked_at,
        });
        self.idle_windows.note(windows, busy, in_turn, now);
        self.idle_windows.due(now)
    }

    pub(super) fn next_idle_windows_wait(&self) -> Option<Duration> {
        self.idle_windows.next_wait(Instant::now())
    }

    /// Asks an idle thread's unseen windows to close, and says how many.
    pub(super) fn close_idle_windows(&mut self, thread: &str) -> usize {
        let Some(mgr) = self.manager.as_mut() else {
            return 0;
        };
        let windows: Vec<DesktopWindow> = mgr
            .unseen_windows()
            .filter(|window| window.thread.as_deref() == Some(thread))
            .cloned()
            .collect();
        if !mgr.close_unseen_windows(thread, &windows) {
            return 0;
        }
        let count = windows.len();
        self.idle_windows.asked(thread, windows);
        count
    }

    pub(super) fn windows_closed_while_idle(&self, thread: &str) -> &[DesktopWindow] {
        self.idle_windows.closed(thread)
    }

    pub(super) fn closings(&self) -> &Closings {
        &self.closings
    }

    pub(super) fn closings_mut(&mut self) -> &mut Closings {
        &mut self.closings
    }

    pub(super) fn windows_of(&self, threads: &[String]) -> Option<Open> {
        let Some(manager) = self.manager.as_ref() else {
            return Some(Open::default());
        };
        let windows = manager
            .windows_of(threads)
            .or_else(|| manager.windows_last_told(threads))?;
        let (waited, left) = windows.into_iter().partition(|window| self.closings.counts(window));
        Some(Open { waited, left })
    }

    pub(super) fn is_gone(&self) -> bool {
        self.manager.as_ref().is_none_or(FulcrumWaylandManager::has_no_fulcrum)
    }

    pub(super) fn begin_closing(
        &mut self,
        peer: u64,
        end: End,
        threads: Vec<String>,
        open: Open,
        answers: bool,
    ) -> Begun {
        let manager = self.manager.as_mut().filter(|_| answers);
        let ask = |windows: &[DesktopWindow]| manager.is_some_and(|manager| ask_to_close(manager, windows));
        self.closings.wait(peer, end, threads, open, Instant::now(), ask)
    }

    pub(super) fn note_closings(&mut self, now: Instant) -> (Vec<String>, Vec<String>) {
        let manager = self.manager.as_ref();
        self.closings.note(|threads| manager?.windows_of(threads), now)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_idle_windows_timeout(&mut self, timeout: Duration) {
        self.idle_windows.set_timeout(timeout);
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
