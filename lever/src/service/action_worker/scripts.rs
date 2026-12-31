use super::PendingActions;
use crate::actions::project::{Printed, Script};
use crowbar_protocol::lever::{ProjectScriptRun, ProjectScriptStatus};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

const MAX_RUNNING: usize = 4;

pub(super) struct Running {
    pub(super) current: ProjectScriptRun,
    printed: Printed,
    pub(super) turn: Option<u64>,
    cancel: Arc<AtomicBool>,
    stopped: Arc<OnceLock<bool>>,
    updates: mpsc::Receiver<(ProjectScriptRun, Printed)>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Running {
    pub(super) fn cancel(&self) -> bool {
        if !*self.stopped.get_or_init(|| true) {
            return false;
        }
        self.cancel.store(true, Ordering::Release);
        true
    }

    pub(super) fn matches(&self, thread: &str, turn: Option<u64>) -> bool {
        self.current.thread_id.as_deref() == Some(thread) && turn.is_none_or(|n| self.turn == Some(n))
    }
}

impl PendingActions {
    pub(in crate::service) fn running_in_copy(&self, folder: &str) -> bool {
        self.scripts
            .values()
            .any(|entry| std::path::Path::new(&entry.current.cwd).starts_with(folder))
    }

    pub(in crate::service) fn active_scripts(&self) -> impl Iterator<Item = (u64, &ProjectScriptRun)> {
        self.scripts.iter().map(|(&peer, entry)| (peer, &entry.current))
    }

    pub(in crate::service) fn running_script(&self, thread: &str) -> bool {
        self.scripts.values().any(|entry| entry.matches(thread, None))
    }

    pub(in crate::service) fn project_scripts(&self, scope: &crate::store::ArchiveScope) -> Vec<String> {
        let mut ids: Vec<_> = self
            .scripts
            .values()
            .filter(|entry| {
                entry.current.project == scope.project.id
                    || scope.threads.iter().any(|thread| entry.matches(&thread.id, None))
            })
            .map(|entry| entry.current.run_id.clone())
            .collect();
        ids.sort_unstable();
        ids
    }

    pub(in crate::service) fn has_initial_script(&self, thread: &str) -> bool {
        self.scripts
            .values()
            .any(|entry| entry.turn.is_none() && entry.matches(thread, None))
    }

    pub(in crate::service) fn start_script(
        &mut self,
        peer: u64,
        script: Script,
        turn: Option<u64>,
    ) -> Result<(), &'static str> {
        self.start_checked_script(peer, script, turn, None)
    }

    pub(in crate::service) fn start_checked_script(
        &mut self,
        peer: u64,
        mut script: Script,
        turn: Option<u64>,
        mut check: Option<crate::project::recovery::integration::Check>,
    ) -> Result<(), &'static str> {
        if self.scripts.len() >= MAX_RUNNING
            || self.active.contains_key(&peer)
            || self.scripts.contains_key(&peer)
            || script
                .run
                .thread_id
                .as_deref()
                .is_some_and(|thread| self.scripts.values().any(|other| other.matches(thread, None)))
        {
            return Err(
                "Another action is running here or all action workers are busy. Wait for a result or stop an action.",
            );
        }
        let failed = "Could not start the project action worker.";
        let mut wake = self
            .wake_tx
            .as_ref()
            .and_then(|socket| socket.try_clone().ok())
            .ok_or(failed)?;
        let (tx, updates) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(OnceLock::new());
        let entry = Running {
            current: script.run.clone(),
            printed: Printed::default(),
            turn,
            cancel: cancel.clone(),
            stopped: stopped.clone(),
            updates,
        };
        std::thread::Builder::new()
            .name("project-action".into())
            .spawn(move || {
                let destination = script.destination.clone();
                if let Some(check) = &mut check
                    && check.record(&script.run, &destination).is_err()
                {
                    script.run.status = ProjectScriptStatus::Failed;
                    script.run.diagnostic = Some(
                        "The saved result no longer matches this folder. No command ran. Review the result again."
                            .into(),
                    );
                    let _ = tx.send((script.run, Printed::default()));
                    let _ = wake.write_all(&[1]);
                    return;
                }
                let mut finished = script.run(&cancel, |progress, printed| {
                    if tx.try_send((progress.clone(), printed.clone())).is_ok() {
                        let _ = wake.write_all(&[1]);
                    }
                });
                if *stopped.get_or_init(|| false) && finished.0.status == ProjectScriptStatus::Succeeded {
                    finished.0.status = ProjectScriptStatus::Stopped;
                    finished.0.diagnostic = Some("The action was stopped. Check any files it wrote.".into());
                }
                if let Some(mut check) = check
                    && check.record(&finished.0, &destination).is_err()
                {
                    finished.0.status = ProjectScriptStatus::Failed;
                    finished.0.diagnostic =
                        Some("The files changed or Lever couldn’t save this check. Review the result again.".into());
                }
                let _ = tx.send(finished);
                let _ = wake.write_all(&[1]);
            })
            .map_err(|_| failed)?;
        self.scripts.insert(peer, entry);
        Ok(())
    }

    pub(in crate::service) fn cancel_script(&self, id: &str) -> bool {
        let Some(entry) = self.scripts.values().find(|entry| entry.current.run_id == id) else {
            return false;
        };
        entry.cancel()
    }

    pub(in crate::service) fn cancel_scripts(&self) {
        for entry in self.scripts.values() {
            entry.cancel();
        }
    }

    pub(in crate::service) fn shutdown_scripts(&mut self) {
        self.cancel_scripts();
        let deadline = Instant::now() + Duration::from_secs(3);
        for (_, entry) in self.scripts.drain() {
            while let Ok((run, _)) = entry
                .updates
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if run.status.finished() {
                    break;
                }
            }
        }
    }

    pub(in crate::service) fn script_updates(&mut self) -> Vec<(u64, ProjectScriptRun, Printed)> {
        let mut updates = Vec::new();
        self.scripts.retain(|&peer, entry| {
            loop {
                match entry.updates.try_recv() {
                    Ok((run, printed)) => (entry.current, entry.printed) = (run, printed),
                    Err(mpsc::TryRecvError::Empty) => return true,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        entry.current.status = ProjectScriptStatus::Failed;
                        entry.current.diagnostic = Some(
                            "The action worker ended without a result. Check the destination before retrying.".into(),
                        );
                    }
                }
                updates.push((peer, entry.current.clone(), entry.printed.clone()));
                if entry.current.status.finished() {
                    return false;
                }
            }
        });
        updates
    }
}
