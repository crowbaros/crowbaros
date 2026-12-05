//! Events from Base and from a thread's project, for the waits (ADR 0052,
//! #591): a service starts or fails, a notification comes, and a file in the
//! thread's project folder changes.
//!
//! - **Services.** Lever reads Base's service report
//!   (`--services-report`, [`crate::service_report`]) while a turn works or
//!   a wait on a service is set, and compares each report with the last.
//! - **Notifications.** The shell tells Lever, on the surface socket only
//!   the shell's account reaches, which app sent each notification it is
//!   given (`notified`). Never its text. Lever puts the time on it.
//! - **Files.** Lever watches the folders a wait on a file names, all under
//!   the thread's project folder ([`crate::project_files`]), and passes a
//!   change on only as a path under that folder.
//!
//! Each event says no more than the desktop context would: a service's
//! name, an app's name and a time, a path in the project. Lever keeps the
//! last [`MAX_MACHINE_EVENTS`] services' and notifications' events, and as
//! many of each thread's files', before a wait takes them.

use super::Service;
use super::wire::{RequestOutcome, error_outcome, unix_now};
use crate::log::{Event, Log};
use crate::project_files::{FileChange, ProjectFiles};
use crate::service_report::{self, Change, ReportWatcher, ServiceState};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Most events of one kind Lever keeps before a wait takes them: services',
/// notifications', and each thread's files'.
pub const MAX_MACHINE_EVENTS: usize = 64;
/// The longest app name a notification event carries.
pub const MAX_APP_NAME: usize = crowbar_ipc::notifications::MAX_APP_NAME;
/// How often Lever tries again to watch Base's service report when it could not.
const REPORT_RETRY: Duration = Duration::from_secs(5);
/// A report older than this is not being written: Monitor refuses one too.
const REPORT_STALE: Duration = Duration::from_secs(20);

/// One event from Base or a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MachineEvent {
    Service {
        name: String,
        change: Change,
    },
    Notification {
        app: String,
        at: i64,
    },
    /// `path` is under the thread's project folder, and relative to it.
    File {
        path: String,
        change: FileChange,
    },
}

#[derive(Debug, Clone)]
pub(super) struct Sequenced {
    pub(super) seq: u64,
    pub(super) event: MachineEvent,
}

/// Whose a scope of the project files is.
struct FileScope {
    thread_id: String,
    root: PathBuf,
    /// The path its wait wants, relative to `root`; `None` for all of it.
    want: Option<String>,
    /// It watches a folder and all under it, not the folder a path is in.
    recursive: bool,
    /// For a wait on a path in the folder it watches: whether something is
    /// at that path, so its folder going tells it `removed` only then.
    present: bool,
}

/// Whether a wait on `want` (relative to the project folder, `None` for all
/// of it) hears a change at `path`: `want` itself, or under it, and never
/// inside `.git` below it, as a wait on the whole project does not go there.
pub(super) fn file_wanted(want: Option<&str>, path: &str) -> bool {
    let rest = match want {
        None => path,
        Some(want) if path == want => return true,
        Some(want) => match path.strip_prefix(want).and_then(|r| r.strip_prefix('/')) {
            Some(rest) => rest,
            None => return false,
        },
    };
    // A `.git` folder itself may be told of; nothing inside it.
    let mut parts: Vec<&str> = rest.split('/').collect();
    parts.pop();
    !parts.contains(&".git")
}

#[derive(Default)]
pub(super) struct MachineEvents {
    report_path: Option<PathBuf>,
    report: Option<ReportWatcher>,
    report_tried: Option<Instant>,
    last_report: Option<BTreeMap<String, ServiceState>>,
    pub(super) services: VecDeque<Sequenced>,
    pub(super) notifications: VecDeque<Sequenced>,
    heard_notification: bool,
    files: Option<ProjectFiles>,
    scopes: HashMap<String, FileScope>,
    pub(super) file_events: HashMap<String, VecDeque<Sequenced>>,
    /// Scopes Lever stopped watching because their folder went, for the
    /// waits that hold them to watch again.
    pub(super) lost_scopes: HashSet<String>,
    /// Event sequence numbers an in-turn wait of each thread has taken.
    pub(super) consumed: HashMap<String, HashSet<u64>>,
}

fn push_bounded(buf: &mut VecDeque<Sequenced>, ev: Sequenced) {
    while buf.len() >= MAX_MACHINE_EVENTS {
        buf.pop_front();
    }
    buf.push_back(ev);
}

impl MachineEvents {
    pub(super) fn poll_fds(&self) -> Vec<RawFd> {
        self.report
            .iter()
            .map(ReportWatcher::raw_fd)
            .chain(self.files.iter().map(ProjectFiles::raw_fd))
            .collect()
    }

    /// The events `thread_id` may hear after `seq`, oldest first.
    pub(super) fn events_after(&self, thread_id: &str, seq: u64) -> Vec<&Sequenced> {
        let mut out: Vec<&Sequenced> = self
            .services
            .iter()
            .chain(self.notifications.iter())
            .chain(self.file_events.get(thread_id).into_iter().flatten())
            .filter(|ev| ev.seq > seq)
            .collect();
        out.sort_by_key(|ev| ev.seq);
        out
    }

    pub(super) fn drop_thread(&mut self, thread_id: &str) {
        self.file_events.remove(thread_id);
        self.consumed.remove(thread_id);
    }

    pub(super) fn has_file_scope(&self, owner: &str) -> bool {
        self.scopes.contains_key(owner)
    }
}

/// The event as a wait returns it.
pub(super) fn format_machine_event_json(ev: &MachineEvent) -> Value {
    match ev {
        MachineEvent::Service { name, change } => json!({
            "matched": true,
            "event": change.event_name(),
            "service": { "name": name },
        }),
        MachineEvent::Notification { app, at } => json!({
            "matched": true,
            "event": "notification_arrived",
            "notification": { "app": app, "at": at },
        }),
        MachineEvent::File { path, change } => json!({
            "matched": true,
            "event": "file_changed",
            "file": { "path": path, "change": change.name() },
        }),
    }
}

/// A thread's project folder, as Lever watches it: its folder, unless that
/// is the person's home or the root, which are no project.
pub(super) fn project_root(cwd: &str) -> Result<PathBuf, String> {
    let root = Path::new(cwd)
        .canonicalize()
        .map_err(|e| format!("Lever cannot read this thread's project folder {cwd}: {e}"))?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|h| h.canonicalize().ok());
    if root == Path::new("/") || home.as_deref() == Some(root.as_path()) {
        return Err(
            "This thread has no project folder to watch: it works in the home folder. Make it a project first, with make_project."
                .to_string(),
        );
    }
    if !root.is_dir() {
        return Err(format!(
            "This thread's project folder {} is not a folder.",
            root.display()
        ));
    }
    Ok(root)
}

/// A wait's `path`, as a path under the project folder `root`: relative to
/// it, or absolute within it. `None` is the whole folder. It may not leave
/// the folder, nor go through a link.
pub(super) fn project_path(root: &Path, raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = raw.map(str::trim).filter(|r| !r.is_empty() && *r != ".") else {
        return Ok(None);
    };
    let outside = || format!("'path' must be in this thread's project folder, {}.", root.display());
    let given = Path::new(raw);
    let joined = if given.is_absolute() {
        given.to_path_buf()
    } else {
        root.join(given)
    };
    let mut normal = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                if !normal.pop() {
                    return Err(outside());
                }
            }
            Component::CurDir => {}
            other => normal.push(other.as_os_str()),
        }
    }
    let rel = normal.strip_prefix(root).map_err(|_| outside())?.to_path_buf();
    // The part of it that is there now is what it says: no link on the way.
    let mut existing = normal.clone();
    while std::fs::symlink_metadata(&existing).is_err() {
        if !existing.pop() {
            return Err(outside());
        }
    }
    let real = existing.canonicalize().map_err(|_| outside())?;
    if real != existing {
        return Err(format!(
            "'path' goes through a link, at {}. Lever watches no link: name a folder inside the project.",
            existing.display()
        ));
    }
    if !real.starts_with(root) {
        return Err(outside());
    }
    let text = rel
        .to_str()
        .ok_or_else(|| "'path' must be text Lever can read.".to_string())?
        .to_string();
    Ok((!text.is_empty()).then_some(text))
}

/// The folder Lever watches for a wait on `rel` under `root`: a folder and
/// all under it, or the folder a file is in.
fn scope_dir(root: &Path, rel: Option<&str>) -> (PathBuf, bool) {
    let Some(rel) = rel else {
        return (root.to_path_buf(), true);
    };
    let path = root.join(rel);
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
        (path, true)
    } else {
        (path.parent().unwrap_or(root).to_path_buf(), false)
    }
}

impl Service {
    /// Where Base's service report is (`--services-report`).
    pub fn set_services_report(&mut self, path: PathBuf) {
        self.waits.machine.report_path = Some(path);
    }

    /// Whether Lever reads the service report now: while a turn works, so a
    /// wait in it hears what changed since it began, or while a wait on a
    /// service is set.
    fn wants_report(&self) -> bool {
        !self.turns.working_turns.is_empty() || self.waits.has_service_wait() || self.later_has_service_wait()
    }

    /// Starts reading the report, when Lever was given one. It fails closed:
    /// a wait on a service is refused while Lever cannot read it.
    pub(super) fn ensure_services_report(&mut self) -> Result<(), String> {
        let machine = &mut self.waits.machine;
        let Some(path) = machine.report_path.clone() else {
            return Err("Service events are not available: Lever was not given Base's service report.".to_string());
        };
        if machine.report.is_none() {
            // Every way this fails is tried again after a while, not at once.
            machine.report_tried = Some(Instant::now());
        }
        // A report no one writes any more would hold a wait that never
        // comes, whether or not Lever watches it already.
        let age = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map_err(|e| format!("Service events are not available right now: {}: {e}", path.display()))?
            .elapsed()
            .unwrap_or_default();
        if age > REPORT_STALE {
            return Err(format!(
                "Service events are not available right now: Base's service report was last written {} s ago.",
                age.as_secs()
            ));
        }
        if machine.report.is_some() {
            return Ok(());
        }
        let watcher = ReportWatcher::open(&path)
            .map_err(|e| format!("Service events are not available right now: {}: {e}", path.display()))?;
        // What the first report says is where Lever starts from.
        machine.last_report = service_report::read(&path)
            .ok()
            .map(|text| service_report::parse(&text));
        machine.report = Some(watcher);
        Ok(())
    }

    fn drain_services_report(&mut self) {
        let Some(watcher) = self.waits.machine.report.as_ref() else {
            return;
        };
        if !watcher.changed() {
            return;
        }
        let Ok(text) = service_report::read(watcher.path()) else {
            return;
        };
        let now = service_report::parse(&text);
        let (changes, kept) = match self.waits.machine.last_report.take() {
            Some(before) => (
                service_report::changes(&before, &now),
                service_report::merge(before, now),
            ),
            None => (Vec::new(), now),
        };
        self.waits.machine.last_report = Some(kept);
        for (name, change) in changes {
            let seq = self.waits.alloc_seq();
            push_bounded(
                &mut self.waits.machine.services,
                Sequenced {
                    seq,
                    event: MachineEvent::Service { name, change },
                },
            );
        }
    }

    /// Reads the report while it is wanted, and lets it go when not.
    fn sync_services_report(&mut self) {
        if self.wants_report() {
            let due = self
                .waits
                .machine
                .report_tried
                .is_none_or(|at| at.elapsed() >= REPORT_RETRY);
            if self.waits.machine.report.is_none() && due {
                let _ = self.ensure_services_report();
            }
        } else if self.waits.machine.report.is_some() {
            self.waits.machine.report = None;
            self.waits.machine.last_report = None;
            // The next turn reads it again at once.
            self.waits.machine.report_tried = None;
        }
    }

    /// When Lever next tries again to read the service report.
    pub(super) fn machine_next_timeout(&self) -> Option<Duration> {
        let machine = &self.waits.machine;
        (machine.report_path.is_some() && machine.report.is_none() && self.wants_report()).then(|| {
            machine
                .report_tried
                .map_or(Duration::ZERO, |at| REPORT_RETRY.saturating_sub(at.elapsed()))
        })
    }

    /// `notified`: the shell was given a notification by `app`.
    pub(super) fn handle_notified(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(raw) = value.get("app").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a string app field.");
        };
        let app = crowbar_ipc::notifications::clean_text(raw, MAX_APP_NAME, false);
        let app = app.trim().to_string();
        if app.is_empty() {
            return error_outcome("invalid-request", "Expected the name of the app that sent it.");
        }
        let seq = self.waits.alloc_seq();
        push_bounded(
            &mut self.waits.machine.notifications,
            Sequenced {
                seq,
                event: MachineEvent::Notification { app, at: unix_now() },
            },
        );
        if !self.waits.machine.heard_notification {
            self.waits.machine.heard_notification = true;
            let _ = log.write(
                Event::Waits,
                "the shell told of a notification, the first since Lever started",
            );
        }
        RequestOutcome {
            reply: Some(json!({ "reply": "ok" })),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// The project folder of `thread_id`, as Lever watches it.
    pub(super) fn thread_project_root(&self, thread_id: &str) -> Result<PathBuf, String> {
        let meta = self
            .store
            .thread_meta(thread_id)
            .map_err(|e| format!("Lever could not read the thread: {e}"))?
            .ok_or_else(|| "Lever has no record of this thread.".to_string())?;
        project_root(&meta.cwd)
    }

    /// Watches what a wait on `rel` under `thread_id`'s project folder
    /// covers, for `owner`.
    pub(super) fn add_file_scope(&mut self, owner: &str, thread_id: &str, rel: Option<&str>) -> Result<(), String> {
        let root = self.thread_project_root(thread_id)?;
        // Checked again each time, as after a restart: what was a folder
        // when the wait was set may be a link now.
        project_path(&root, rel)?;
        let (dir, mut recursive) = scope_dir(&root, rel);
        let machine = &mut self.waits.machine;
        if machine.files.is_none() {
            machine.files = Some(ProjectFiles::new().map_err(|e| format!("Lever cannot watch files: {e}"))?);
        }
        let files = machine.files.as_mut().expect("made above");
        files.add_scope(owner, &dir, recursive)?;
        if !recursive {
            // A folder made at the path between the look and the watch on
            // the folder it is in brings no event: look again.
            let (again, folder) = scope_dir(&root, rel);
            if folder {
                files.add_scope(owner, &again, true)?;
                recursive = true;
            }
        }
        // Read once the watch is in place: what changes after comes as an event.
        let present = std::fs::symlink_metadata(root.join(rel.unwrap_or(""))).is_ok();
        machine.scopes.insert(
            owner.to_string(),
            FileScope {
                thread_id: thread_id.to_string(),
                root,
                want: rel.map(str::to_string),
                recursive,
                present,
            },
        );
        Ok(())
    }

    /// Stops watching every scope no wait holds any more.
    fn sync_file_scopes(&mut self) {
        let later = self.later_file_owners();
        // The threads with a wait on a file, watched now or not.
        let mut waiting: HashSet<String> = self.waits.file_threads();
        waiting.extend(self.later_file_threads());
        let mut wanted: HashSet<String> = self.waits.file_owners();
        wanted.extend(later.iter().cloned());
        let machine = &mut self.waits.machine;
        // Only a wait that outlasts its turn watches its files again.
        machine.lost_scopes.retain(|owner| later.contains(owner));
        let gone: Vec<String> = machine
            .scopes
            .keys()
            .filter(|o| !wanted.contains(*o))
            .cloned()
            .collect();
        for owner in gone {
            machine.scopes.remove(&owner);
            if let Some(files) = machine.files.as_mut() {
                files.remove_scope(&owner);
            }
        }
        if machine.files.as_ref().is_some_and(ProjectFiles::is_empty) {
            machine.files = None;
        }
        // What no wait of a thread can take any more is let go.
        machine.file_events.retain(|thread, _| waiting.contains(thread));
    }

    /// Stops watching the files of `thread_id`'s waits: its project moved.
    /// The waits that outlast their turn watch the new folder again.
    pub(super) fn forget_thread_file_scopes(&mut self, thread_id: &str) {
        let machine = &mut self.waits.machine;
        let owners: Vec<String> = machine
            .scopes
            .iter()
            .filter(|(_, s)| s.thread_id == thread_id)
            .map(|(o, _)| o.clone())
            .collect();
        for owner in owners {
            machine.scopes.remove(&owner);
            if let Some(files) = machine.files.as_mut() {
                files.remove_scope(&owner);
            }
            machine.lost_scopes.insert(owner);
        }
        machine.file_events.remove(thread_id);
    }

    /// Reads what changed in the projects; returns whether more waits.
    fn drain_project_files(&mut self) -> bool {
        let Some(files) = self.waits.machine.files.as_mut() else {
            return false;
        };
        let drained = files.drain();
        let more = drained.more;
        let mut changed = drained.events;
        // Whether something is at the path a wait on a path in its folder wants.
        for (ev, owners) in &changed {
            for owner in owners {
                if let Some(scope) = self.waits.machine.scopes.get_mut(owner)
                    && !scope.recursive
                    && scope
                        .want
                        .as_deref()
                        .is_some_and(|want| scope.root.join(want) == ev.path)
                {
                    scope.present = ev.change != FileChange::Removed;
                }
            }
        }
        for (owner, dir, folder) in drained.lost {
            // The folder a wait watched went: that is a change to it, as
            // removing a file is to a wait on the file. A wait on a file in
            // that folder hears its file removed.
            let path = match self.waits.machine.scopes.get(&owner) {
                // Nothing was at the path a wait on a file wants: its folder
                // going removes nothing of its.
                Some(FileScope { present: false, .. }) if !folder => {
                    self.waits.machine.lost_scopes.insert(owner);
                    continue;
                }
                Some(FileScope {
                    root, want: Some(want), ..
                }) if !folder => root.join(want),
                _ => dir,
            };
            changed.push((
                crate::project_files::FileEvent {
                    path,
                    change: FileChange::Removed,
                },
                vec![owner.clone()],
            ));
            self.waits.machine.lost_scopes.insert(owner);
        }
        // A wait on a folder that was not there watches the folder it would
        // be in. When the folder is made, Lever watches it, and all in it.
        let mut made: Vec<(String, String, String)> = Vec::new();
        for (ev, owners) in &changed {
            if ev.change != FileChange::Created {
                continue;
            }
            for owner in owners {
                if let Some(scope) = self.waits.machine.scopes.get(owner)
                    && !scope.recursive
                    && let Some(want) = &scope.want
                    && scope.root.join(want) == ev.path
                    && !made.iter().any(|(o, _, _)| o == owner)
                    && std::fs::symlink_metadata(&ev.path).is_ok_and(|m| m.is_dir())
                {
                    // Once per wait, however often the batch made it.
                    made.push((owner.clone(), scope.thread_id.clone(), want.clone()));
                }
            }
        }
        if changed.is_empty() {
            // A scope lost with nothing to tell is still let go, so its wait
            // watches its folder again.
            self.forget_lost_scopes();
            return more;
        }
        // A thread moved to another folder since its wait was set hears
        // nothing of the old one.
        let mut roots: HashMap<String, Option<PathBuf>> = HashMap::new();
        for (ev, owners) in changed {
            // Each thread once, with what its waits on this change want.
            let mut threads: HashMap<(String, PathBuf), Vec<Option<String>>> = HashMap::new();
            for scope in owners.iter().filter_map(|o| self.waits.machine.scopes.get(o)) {
                threads
                    .entry((scope.thread_id.clone(), scope.root.clone()))
                    .or_default()
                    .push(scope.want.clone());
            }
            if threads.is_empty() {
                continue;
            }
            let seq = self.waits.alloc_seq();
            for ((thread_id, root), wants) in threads {
                let current = roots
                    .entry(thread_id.clone())
                    .or_insert_with(|| self.thread_project_root(&thread_id).ok());
                if current.as_deref() != Some(root.as_path()) {
                    continue;
                }
                let Some(rel) = ev
                    .path
                    .strip_prefix(&root)
                    .ok()
                    .and_then(Path::to_str)
                    .filter(|r| !r.is_empty())
                else {
                    continue;
                };
                // Kept only for a wait that hears it, so the buffer is not
                // filled with what no wait wants.
                if !wants.iter().any(|want| file_wanted(want.as_deref(), rel)) {
                    continue;
                }
                push_bounded(
                    self.waits.machine.file_events.entry(thread_id).or_default(),
                    Sequenced {
                        seq,
                        event: MachineEvent::File {
                            path: rel.to_string(),
                            change: ev.change,
                        },
                    },
                );
            }
        }
        for (owner, thread_id, want) in made {
            // Where it cannot be watched, the parent's watch went with the
            // attempt; a wait that outlasts its turn is tried again.
            if self.add_file_scope(&owner, &thread_id, Some(&want)).is_err() {
                self.waits.machine.lost_scopes.insert(owner);
            }
        }
        self.forget_lost_scopes();
        more
    }

    /// Lets go of what Lever keeps of each scope it no longer watches.
    fn forget_lost_scopes(&mut self) {
        let lost: Vec<String> = self.waits.machine.lost_scopes.iter().cloned().collect();
        for owner in lost {
            if !self.waits.machine.files.as_ref().is_some_and(|f| f.has_scope(&owner)) {
                self.waits.machine.scopes.remove(&owner);
            }
        }
    }

    /// Reads what Base and the projects say changed.
    pub(super) fn drain_machine_sources(&mut self) {
        self.drain_services_report();
        self.drain_project_files();
    }

    /// Reads all that waits, even past one wake's bound, so what changed
    /// before now is told before now: as when a Stop's hold lifts.
    pub(super) fn drain_machine_sources_fully(&mut self) {
        self.drain_services_report();
        // Bounded too: a folder that never stops changing ends it.
        for _ in 0..64 {
            if !self.drain_project_files() {
                break;
            }
        }
    }

    /// Keeps reading what a wait needs, and lets the rest go.
    pub(super) fn sync_machine_sources(&mut self) {
        self.sync_services_report();
        self.sync_file_scopes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-machine-{tag}-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn a_path_stays_in_the_project_and_goes_through_no_link() {
        let root = temp_root("paths");
        let outside = temp_root("paths-outside");
        std::os::unix::fs::symlink(&outside, root.join("away")).unwrap();
        assert_eq!(project_path(&root, None).unwrap(), None);
        assert_eq!(project_path(&root, Some(".")).unwrap(), None);
        assert_eq!(project_path(&root, Some("src")).unwrap().as_deref(), Some("src"));
        assert_eq!(
            project_path(&root, Some("./src/../src/main.rs")).unwrap().as_deref(),
            Some("src/main.rs")
        );
        let abs = root.join("src/new/file.txt");
        assert_eq!(
            project_path(&root, abs.to_str()).unwrap().as_deref(),
            Some("src/new/file.txt"),
            "a path not there yet is fine"
        );
        assert!(project_path(&root, Some("../x")).is_err());
        assert!(project_path(&root, Some("/etc/passwd")).is_err());
        assert!(project_path(&root, outside.to_str()).is_err());
        let err = project_path(&root, Some("away/secret")).unwrap_err();
        assert!(err.contains("link"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_wait_hears_its_path_and_under_it_and_nothing_inside_git_below_it() {
        assert!(file_wanted(None, "src/main.rs"));
        assert!(file_wanted(None, ".git"));
        assert!(!file_wanted(None, ".git/HEAD"));
        assert!(!file_wanted(None, "sub/.git/index"));
        assert!(file_wanted(Some("out"), "out"));
        assert!(file_wanted(Some("out"), "out/app"));
        assert!(!file_wanted(Some("out"), "outside/app"));
        assert!(!file_wanted(Some("out/app"), "out/b"));
        assert!(file_wanted(Some(".git"), ".git/HEAD"));
    }

    #[test]
    fn the_home_folder_and_the_root_are_no_project() {
        assert!(project_root("/").is_err());
        if let Some(home) = std::env::var_os("HOME") {
            let err = project_root(home.to_str().unwrap()).unwrap_err();
            assert!(err.contains("make_project"), "{err}");
        }
        let root = temp_root("root");
        assert_eq!(project_root(root.to_str().unwrap()).unwrap(), root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_notification_event_carries_the_app_and_the_time_and_nothing_else() {
        let ev = format_machine_event_json(&MachineEvent::Notification {
            app: "Firefox".into(),
            at: 1_796_457_600,
        });
        assert_eq!(
            ev,
            json!({ "matched": true, "event": "notification_arrived", "notification": { "app": "Firefox", "at": 1_796_457_600 } })
        );
    }
}
