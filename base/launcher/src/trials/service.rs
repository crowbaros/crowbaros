// SPDX-License-Identifier: MIT

use super::{Client, Mode, Session, Ticket, stale};
use crate::{InFlight, WriteLocks, disconnected, person_state, sys::Account};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{self, AppearanceError, AppearancePaths, ThemeTrial},
};
use crowbar_ipc::{
    cgroup::{self, CgroupCaller, DEFAULT_LEVER_CGROUP_PATH},
    line::{read_buffered_request_line, write_json_line},
    peer_cred,
    process::peer_invocation,
};
use crowbar_protocol::launcher::{
    EditPreview, EditReady, MAX_TRIAL_PALETTE_BYTES, Reply, TrialApplied, TrialCanceled, TrialCommand, TrialPalette,
    TrialReview, TrialStatus,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use serde_json::Value;
use std::{
    io::{self, BufReader, Read},
    os::unix::net::{UnixDatagram, UnixStream},
    sync::{Arc, Condvar, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

const MAX_OBSERVERS: usize = 64;

pub(crate) enum Wake {
    Change,
    Peer,
}

pub(crate) struct Listener {
    receiver: UnixDatagram,
    pub(crate) signal: Arc<UnixDatagram>,
}

impl Listener {
    pub(crate) fn wait(&self, peer: &UnixStream, until: Option<Instant>) -> io::Result<Wake> {
        let mut fds = [
            PollFd::new(peer, PollFlags::IN),
            PollFd::new(&self.receiver, PollFlags::IN),
        ];
        loop {
            let remaining = until.map(|end| end.saturating_duration_since(Instant::now()));
            let timeout = remaining
                .map(Timespec::try_from)
                .transpose()
                .map_err(io::Error::other)?;
            match poll(&mut fds, timeout.as_ref()) {
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
                Ok(0) => return Ok(Wake::Change),
                Ok(_) if !fds[0].revents().is_empty() => return Ok(Wake::Peer),
                Ok(_) => {
                    for _ in 0..64 {
                        if self.receiver.recv(&mut [0]).is_err() {
                            break;
                        }
                    }
                    return Ok(Wake::Change);
                }
            }
        }
    }
}

#[derive(Default)]
struct State {
    session: Session,
    staging: usize,
    sequence: u64,
    listeners: Vec<Weak<UnixDatagram>>,
}

struct Slot<'a>(&'a Trials);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        WriteLocks::lock(&self.0.state).staging -= 1;
        self.0.available.notify_all();
    }
}

pub(crate) struct Trials {
    state: Mutex<State>,
    available: Condvar,
    pub(crate) observers: Arc<InFlight>,
}

impl Default for Trials {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            available: Condvar::new(),
            observers: InFlight::new(MAX_OBSERVERS),
        }
    }
}

fn unavailable(_: impl std::fmt::Display) -> ActionError {
    ActionError::unavailable("Could not connect the preview to this session.")
}

fn caller(stream: &UnixStream) -> Result<Client, ActionError> {
    let peer = peer_cred(stream).map_err(unavailable)?;
    let group = cgroup::caller_for_peer_under(stream, peer.pid, DEFAULT_LEVER_CGROUP_PATH).map_err(unavailable)?;
    client_in(group, || {
        Ok(Client::Person {
            pid: peer.pid,
            invocation: peer_invocation(stream).map_err(unavailable)?,
        })
    })
}

fn client_in(group: CgroupCaller, person: impl FnOnce() -> Result<Client, ActionError>) -> Result<Client, ActionError> {
    match group {
        CgroupCaller::Thread(thread) => Ok(Client::Agent(thread)),
        CgroupCaller::Other => person(),
        CgroupCaller::Lever | CgroupCaller::UnderLever => Err(ActionError::permission_denied(
            "A preview needs an identifiable Agent thread.",
        )),
        CgroupCaller::StartedByBus => Err(ActionError::permission_denied(
            "The session bus started this program, so it can't preview or apply a theme. Use Quick Themes or Studio Settings.",
        )),
    }
}

fn safe_error(error: AppearanceError) -> ActionError {
    ActionError::new(error.kind(), person_state::theme_error(error))
}

fn draft_error(error: ActionError) -> ActionError {
    let message = match error.kind {
        ErrorKind::Conflict => "The draft or its picture changed. Review the draft again.",
        ErrorKind::Unavailable => "Draft not found. Refresh the library.",
        ErrorKind::PermissionDenied => "No permission to read this draft.",
        ErrorKind::CorruptState => "Check the saved draft and its picture.",
        _ => "Could not preview this draft. Check the saved design.",
    };
    ActionError::new(error.kind, message)
}

fn reviewed_tile(
    paths: &AppearancePaths,
    id: &str,
    background: Option<&str>,
    tile: TrialReview,
) -> Result<ThemeTrial, ActionError> {
    let choice = if tile.wallpaper_only {
        ThemeTrial::stage_background(paths, id, background.ok_or_else(stale)?)
    } else {
        ThemeTrial::stage(paths, id, background)
    }
    .map_err(safe_error)?;
    if tile.base_revision != choice.base_revision()
        || tile.design != appearance::catalog_fingerprint(choice.design())?
        || tile.digest.is_some() && tile.digest != choice.background_digest()
    {
        return Err(stale());
    }
    Ok(choice)
}

impl Trials {
    pub(super) fn with<R>(&self, f: impl FnOnce(&mut Session, Instant) -> R) -> R {
        let mut state = WriteLocks::lock(&self.state);
        let now = Instant::now();
        let pending = state.session.pending.as_ref().map(|t| t.sequence);
        let before = state.session.visible().map(|v| v.ticket.sequence);
        state.session.expire(now);
        let result = f(&mut state.session, now);
        if pending != state.session.pending.as_ref().map(|t| t.sequence) {
            self.available.notify_all();
        }
        if before != state.session.visible().map(|v| v.ticket.sequence) {
            state.sequence = state.sequence.saturating_add(1);
            state.listeners.retain(|weak| {
                if let Some(signal) = weak.upgrade() {
                    let _ = signal.send(&[1]);
                    true
                } else {
                    false
                }
            });
        }
        result
    }

    pub(crate) fn listen(&self) -> io::Result<Listener> {
        let (receiver, signal) = UnixDatagram::pair()?;
        receiver.set_nonblocking(true)?;
        signal.set_nonblocking(true)?;
        let signal = Arc::new(signal);
        let mut state = WriteLocks::lock(&self.state);
        state.listeners.retain(|listener| listener.strong_count() != 0);
        state.listeners.push(Arc::downgrade(&signal));
        Ok(Listener { receiver, signal })
    }

    pub(crate) fn set_locked(&self, locked: bool) {
        self.with(|s, _| s.set_locked(locked));
    }

    pub(crate) fn discard(&self) {
        self.with(|s, _| s.discard());
    }

    pub(crate) fn observe_reset(&self, revision: u64) {
        self.with(|s, _| s.observe_reset(revision));
    }

    pub(crate) fn observe_saved(&self, saved: &crowbar_theme::store::SavedAppearance) {
        self.with(|s, _| s.observe_saved(saved));
    }

    pub(crate) fn current(&self) -> Option<person_state::Overlay> {
        self.with(|s, _| {
            s.visible().map(|v| person_state::Overlay {
                sequence: v.ticket.sequence,
                requires_receipt: v.ticket.client == Client::Shell && v.ticket.connected(),
                choice: v.choice.clone(),
            })
        })
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.with(|s, _| s.visible().map(|v| v.ticket.until))
    }

    pub(crate) fn watch_native(&self, mut stream: UnixStream) {
        let Ok(listener) = self.listen() else { return };
        let mut sent = None;
        loop {
            let deadline = self.deadline();
            let palette = {
                let state = WriteLocks::lock(&self.state);
                TrialPalette {
                    sequence: state.sequence,
                    active: state.session.visible().map(|shown| shown.choice.active(false)),
                    edit: state.session.visible().and_then(|shown| shown.choice.edit().cloned()),
                }
            };
            if sent != Some(palette.sequence) {
                sent = Some(palette.sequence);
                if write_json_line(&mut stream, &Reply::Accepted(palette)).is_err() {
                    return;
                }
            }
            if !matches!(listener.wait(&stream, deadline), Ok(Wake::Change)) {
                return;
            }
        }
    }

    fn acquire(&self, ticket: &Ticket, stream: &UnixStream) -> Result<Slot<'_>, ActionError> {
        let mut state = WriteLocks::lock(&self.state);
        while state.session.preparing(ticket) {
            if Instant::now() >= ticket.until || disconnected(stream) {
                state.session.abort(ticket);
                break;
            }
            if state.staging < 2 {
                state.staging += 1;
                return Ok(Slot(self));
            }
            (state, _) = self
                .available
                .wait_timeout(state, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner);
        }
        Err(stale())
    }

    fn stage(
        &self,
        stream: &UnixStream,
        paths: &AppearancePaths,
        client: &Client,
        mode: Mode,
        prepare: impl FnOnce() -> Result<ThemeTrial, ActionError>,
    ) -> Result<(Value, Option<Ticket>), ActionError> {
        let token = super::trial_id()?;
        let read_saved = || {
            paths
                .theme_store()
                .display_appearance()
                .map_err(|_| ActionError::corrupt_state("Cannot read the saved appearance revision."))
        };
        let saved = read_saved()?;
        let ticket = self.with(|s, now| {
            if disconnected(stream) {
                return Err(stale());
            }
            s.observe_saved(&saved);
            s.reserve(client, mode, now, token)
        })?;
        let _slot = self.acquire(&ticket, stream)?;
        let result = prepare().and_then(|choice| {
            if *client == Client::Shell && choice.replaces_pin() {
                return Err(ActionError::conflict(
                    "Follow the theme wallpaper before previewing a different picture.",
                ));
            }
            if choice.edit().is_some() {
                self.observe_saved(&read_saved()?);
            }
            Ok(choice)
        });
        self.with(|s, now| {
            if result.is_err() || disconnected(stream) {
                s.abort(&ticket);
                return Err(result.err().unwrap_or_else(stale));
            }
            let info = s.publish(&ticket, result?, now)?;
            Ok((Reply::Accepted(info).to_value(), Some(ticket)))
        })
    }

    fn refresh_trials(&self, paths: &AppearancePaths) {
        if self.with(|s, _| s.visible().is_some() || s.pending.is_some())
            && let Ok(saved) = paths.theme_store().display_appearance()
        {
            self.observe_saved(&saved);
        }
    }

    pub(crate) fn shell_edit(
        &self,
        person: &Account,
        write: impl FnOnce() -> Result<Value, String>,
    ) -> Result<Value, String> {
        self.refresh_trials(&person_state::appearance_paths(person));
        self.with(|s, _| {
            if s.applying
                || s.pending.as_ref().is_some_and(|t| !t.client.unattended(t.connected()))
                || s.visible()
                    .is_some_and(|v| !v.ticket.client.unattended(v.ticket.connected()))
            {
                return Err("Finish the current appearance preview first.".to_string());
            }
            s.pending = None;
            s.applying = true;
            Ok(())
        })?;
        let result = write();
        self.finish_apply(result.is_ok());
        result
    }

    fn finish_apply(&self, committed: bool) {
        self.with(|s, _| {
            s.applying = false;
            if committed {
                s.visible = None;
            }
        });
    }

    fn apply(
        &self,
        paths: &AppearancePaths,
        client: &Client,
        id: &str,
        background: Option<&str>,
        trial_id: Option<&str>,
    ) -> Result<Value, ActionError> {
        let current = self.with(|s, _| s.begin_apply(client, id, background, trial_id))?;
        let from_agent = matches!(client, Client::Agent(_));
        let result = if let Some(shown) = current {
            shown.choice.apply(paths, from_agent, || {
                self.with(|s, _| s.visible().is_some_and(|v| v.ticket.id == shown.ticket.id))
            })
        } else {
            ThemeTrial::apply_fresh(paths, id, background, from_agent)
        };
        self.finish_apply(result.is_ok());
        let saved = result.map_err(safe_error)?;
        let applications = saved
            .applications
            .ok_or_else(|| ActionError::internal("Application status is missing."))?;
        Ok(Reply::Accepted(TrialApplied {
            appearance: saved.appearance,
            applications,
        })
        .to_value())
    }

    fn read_edit(
        &self,
        paths: &AppearancePaths,
        client: &Client,
        stream: &UnixStream,
    ) -> Result<ThemeTrial, ActionError> {
        let previous = self.with(|s, _| {
            s.visible()
                .filter(|shown| shown.ticket.owned_by(client))
                .and_then(|shown| Some((shown.choice.wallpaper()?.revision.clone(), shown.choice.edit_pixels()?)))
        });
        let ready = EditReady {
            wallpaper_revision: previous.as_ref().map(|(revision, _)| revision.clone()),
        };
        write_json_line(&mut &*stream, &Reply::Accepted(ready)).map_err(unavailable)?;
        let mut reader = BufReader::new(stream);
        let invalid = || ActionError::invalid_input("Invalid desktop preview.");
        let line = read_buffered_request_line(&mut reader, MAX_TRIAL_PALETTE_BYTES).map_err(|_| invalid())?;
        let edit: EditPreview<crowbar_theme::ActiveTheme> = serde_json::from_slice(&line).map_err(|_| invalid())?;
        let count = edit.wallpaper_bytes as usize;
        let pixels = if count == 0 {
            None
        } else if !(crowbar_theme::wallpaper::HEADER_LEN..=crowbar_theme::wallpaper::MAX_FILE_BYTES).contains(&count) {
            return Err(invalid());
        } else if let Some((revision, pixels)) = previous
            && edit.active.background_revision.as_ref() == Some(&revision)
        {
            Some(pixels)
        } else {
            let mut data = vec![0; count];
            reader.read_exact(&mut data).map_err(|_| invalid())?;
            Some(Arc::new(data))
        };
        if !reader.buffer().is_empty() {
            return Err(invalid());
        }
        ThemeTrial::stage_edit(paths, edit, pixels).map_err(|error| match error.kind {
            ErrorKind::Conflict => stale(),
            _ => invalid(),
        })
    }

    fn command(
        &self,
        paths: &AppearancePaths,
        client: &Client,
        stream: &UnixStream,
        command: TrialCommand,
    ) -> Result<(Value, Option<Ticket>), ActionError> {
        if !matches!(
            command,
            TrialCommand::Preview { .. }
                | TrialCommand::PreviewEdit {}
                | TrialCommand::PreviewDraft { .. }
                | TrialCommand::Browse { .. }
        ) {
            self.refresh_trials(paths);
        }
        let response = match command {
            TrialCommand::Preview {
                id,
                background,
                connected,
            } => {
                return self.stage(stream, paths, client, Mode::trial(connected), || {
                    ThemeTrial::stage(paths, &id, background.as_deref()).map_err(safe_error)
                });
            }
            TrialCommand::PreviewEdit {} => {
                if !matches!(client, Client::Person { .. }) {
                    return Err(ActionError::permission_denied(
                        "A desktop edit needs a personal editor connection.",
                    ));
                }
                return self.stage(stream, paths, client, Mode::Edit, || {
                    self.read_edit(paths, client, stream)
                });
            }
            TrialCommand::PreviewDraft { review, connected } => {
                if *client == Client::Shell {
                    return Err(stale());
                }
                return self.stage(stream, paths, client, Mode::trial(connected), || {
                    ThemeTrial::stage_draft(paths, &review).map_err(draft_error)
                });
            }
            TrialCommand::Browse { id, background, review } => {
                if *client != Client::Shell {
                    return Err(stale());
                }
                return self.stage(stream, paths, client, Mode::Connected, || {
                    reviewed_tile(paths, &id, background.as_deref(), review)
                });
            }
            TrialCommand::Accept {
                invitation,
                base_revision,
            } => {
                let id = super::trial_id()?;
                if disconnected(stream) {
                    return Err(stale());
                }
                let (shown, trial) = self.with(|s, now| {
                    let current = s.visible().ok_or_else(stale)?;
                    if current.choice.base_revision() != base_revision {
                        return Err(stale());
                    }
                    let taken = s.accept(client, &invitation, now, id)?;
                    let info = taken.info(now);
                    Ok((taken, info))
                })?;
                let draft = crowbar_protocol::launcher::TrialDraft {
                    trial,
                    design: appearance::catalog_fingerprint(shown.choice.design())?,
                    digest: shown.choice.background_digest(),
                };
                return Ok((Reply::Accepted(draft).to_value(), Some(shown.ticket)));
            }
            TrialCommand::Apply {
                id,
                background,
                trial_id,
            } => self.apply(paths, client, &id, background.as_deref(), trial_id.as_deref())?,
            TrialCommand::Cancel { trial_id } => {
                self.with(|s, _| s.cancel(client, &trial_id))?;
                let revision = appearance::get(paths).map_err(|err| safe_error(err.into()))?.revision;
                Reply::Accepted(TrialCanceled { revision }).to_value()
            }
            TrialCommand::Current {} => Reply::Accepted(TrialStatus {
                trial: self.with(|s, now| s.status(client, now)),
            })
            .to_value(),
        };
        Ok((response, None))
    }

    pub(crate) fn serve(&self, stream: UnixStream, person: &Account, command: TrialCommand, shell: bool) {
        let client = if shell { Ok(Client::Shell) } else { caller(&stream) };
        let paths = person_state::appearance_paths(person);
        self.serve_as(stream, &paths, client, command);
    }

    fn serve_as(
        &self,
        mut stream: UnixStream,
        paths: &AppearancePaths,
        client: Result<Client, ActionError>,
        command: TrialCommand,
    ) {
        let result = match client {
            Ok(owner) => self.command(paths, &owner, &stream, command),
            Err(_) if matches!(command, TrialCommand::Current {}) => {
                Ok((Reply::Accepted(TrialStatus { trial: None }).to_value(), None))
            }
            Err(error) => Err(error),
        };
        let (response, ticket) = match result {
            Ok(v) => v,
            Err(err) => (Reply::<()>::Refused(serde_json::json!(err)).to_value(), None),
        };
        let delivered = write_json_line(&mut stream, &response).is_ok();
        let Some(ticket) = ticket else { return };
        if delivered && !ticket.connected() {
            return;
        }
        if delivered && let Ok(listener) = self.listen() {
            while self.with(|s, _| s.visible().is_some_and(|shown| shown.ticket.id == ticket.id)) {
                if !matches!(listener.wait(&stream, Some(ticket.until)), Ok(Wake::Change)) {
                    break;
                }
            }
        }
        self.with(|s, _| s.disconnect(&ticket));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_caller_outside_levers_groups_and_the_buses_previews_as_the_person() {
        let person = || Ok(Client::Shell);
        assert!(matches!(client_in(CgroupCaller::Other, person), Ok(Client::Shell)));
        assert!(matches!(
            client_in(CgroupCaller::Thread("t-one".into()), || unreachable!()),
            Ok(Client::Agent(thread)) if thread == "t-one"
        ));
        for group in [
            CgroupCaller::Lever,
            CgroupCaller::UnderLever,
            CgroupCaller::StartedByBus,
        ] {
            let refused = client_in(group, || unreachable!()).err().unwrap();
            assert_eq!(refused.kind, ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn superseded_and_disconnected_waiters_leave_while_both_slots_are_occupied() {
        use std::sync::mpsc;
        let service = Trials::default();
        service.set_locked(false);
        let reserve = || {
            service.with(|s, now| {
                s.reserve(&Client::Shell, Mode::Connected, now, super::super::trial_id().unwrap())
                    .unwrap()
            })
        };
        let (_peer, socket) = UnixStream::pair().unwrap();
        let _first = service.acquire(&reserve(), &socket).unwrap();
        let _second = service.acquire(&reserve(), &socket).unwrap();
        for replace in [true, false] {
            let ticket = reserve();
            let (peer, waiting) = UnixStream::pair().unwrap();
            let (finished, result) = mpsc::channel();
            std::thread::scope(|scope| {
                let service = &service;
                scope.spawn(move || finished.send(service.acquire(&ticket, &waiting).is_err()).unwrap());
                assert!(matches!(
                    result.recv_timeout(Duration::from_millis(30)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ));
                if replace {
                    reserve();
                } else {
                    drop(peer);
                }
                assert!(result.recv_timeout(Duration::from_secs(2)).unwrap());
            });
        }
    }

    #[test]
    fn a_replacement_starts_before_a_canceled_decode_finishes() {
        use std::sync::mpsc;
        let home = crate::tests::Home::new();
        let paths = AppearancePaths::from(&home.store());
        let service = Trials::default();
        service.set_locked(false);
        let (first, socket) = UnixStream::pair().unwrap();
        let (_second, replacement) = UnixStream::pair().unwrap();
        let (started, ready) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        std::thread::scope(|scope| {
            let service = &service;
            let paths = &paths;
            let old = scope.spawn(move || {
                service.stage(&socket, paths, &Client::Shell, Mode::Connected, || {
                    started.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(4)).unwrap();
                    Err(stale())
                })
            });
            ready.recv_timeout(Duration::from_secs(2)).unwrap();
            drop(first);
            let (entered, check) = mpsc::channel();
            let new = scope.spawn(move || {
                service.stage(&replacement, paths, &Client::Shell, Mode::Connected, || {
                    entered.send(()).unwrap();
                    Err(stale())
                })
            });
            let result = check.recv_timeout(Duration::from_secs(2));
            resume.send(()).unwrap();
            result.unwrap();
            assert!(old.join().unwrap().is_err());
            assert!(new.join().unwrap().is_err());
        });
    }

    #[test]
    fn an_already_dismissed_request_cannot_displace_a_newer_pending_preview() {
        let home = crate::tests::Home::new();
        let paths = AppearancePaths::from(&home.store());
        let service = Trials::default();
        service.set_locked(false);
        let newest = service.with(|s, now| {
            s.reserve(&Client::Shell, Mode::Connected, now, super::super::trial_id().unwrap())
                .unwrap()
        });
        let (peer, socket) = UnixStream::pair().unwrap();
        drop(peer);
        let reply = service.command(
            &paths,
            &Client::Shell,
            &socket,
            TrialCommand::Preview {
                id: "nord".into(),
                background: None,
                connected: true,
            },
        );
        assert!(reply.is_err());
        assert!(service.with(|s, _| s.preparing(&newest)));
        assert!(service.current().is_none());
    }

    fn edit(paths: &AppearancePaths) -> ThemeTrial {
        let saved = paths.theme_store().display_appearance().unwrap();
        let edit = EditPreview {
            active: saved.active_without_path(),
            settings: crowbar_protocol::launcher::EditSettings {
                base_revision: saved.revision(),
                reduced_motion: false,
                editor: None,
            },
            keep_wallpaper: true,
            wallpaper_bytes: 0,
        };
        ThemeTrial::stage_edit(paths, edit, None).unwrap()
    }

    fn editor() -> Client {
        Client::Person {
            invocation: crowbar_ipc::process::Invocation::Terminal { leader: 2, started: 31 },
            pid: 3,
        }
    }

    #[test]
    fn another_client_can_preview_after_a_save_before_the_watcher_reports_it() {
        let home = crate::tests::Home::new();
        let paths = AppearancePaths::from(&home.store());
        let service = Trials::default();
        service.set_locked(false);
        let (_peer, socket) = UnixStream::pair().unwrap();
        service
            .stage(&socket, &paths, &editor(), Mode::Edit, || Ok(edit(&paths)))
            .unwrap();
        assert!(service.current().is_some());
        appearance::apply_theme(&paths, "nord", None).unwrap();
        let (reply, _) = service
            .command(
                &paths,
                &Client::Shell,
                &socket,
                TrialCommand::Preview {
                    id: "nullkeel-light".into(),
                    background: None,
                    connected: true,
                },
            )
            .unwrap();
        assert_eq!(reply["base_revision"], 1);
        assert_eq!(reply["theme_id"], "nullkeel-light");
    }

    #[test]
    fn a_save_during_preparation_prevents_publishing_the_old_edit() {
        for notify in [false, true] {
            let home = crate::tests::Home::new();
            let paths = AppearancePaths::from(&home.store());
            let service = Trials::default();
            service.set_locked(false);
            let (_peer, socket) = UnixStream::pair().unwrap();
            let result = service.stage(&socket, &paths, &editor(), Mode::Edit, || {
                let stale = edit(&paths);
                appearance::apply_theme(&paths, "nord", None).unwrap();
                if notify {
                    service.observe_saved(&paths.theme_store().display_appearance().unwrap());
                }
                Ok(stale)
            });
            assert!(matches!(result, Err(error) if error.kind == ErrorKind::Conflict));
            assert!(service.current().is_none());
            assert!(service.with(|s, _| s.pending.is_none()));
        }
    }

    #[test]
    fn a_pending_edit_cannot_hold_the_desktop_after_an_external_save() {
        let home = crate::tests::Home::new();
        let paths = AppearancePaths::from(&home.store());
        let service = Trials::default();
        service.set_locked(false);
        let (_peer, socket) = UnixStream::pair().unwrap();
        let (_other, next) = UnixStream::pair().unwrap();
        let result = service.stage(&socket, &paths, &editor(), Mode::Edit, || {
            let old = edit(&paths);
            appearance::apply_theme(&paths, "nord", None).unwrap();
            service
                .command(
                    &paths,
                    &Client::Shell,
                    &next,
                    TrialCommand::Preview {
                        id: "nullkeel-dark".into(),
                        background: None,
                        connected: true,
                    },
                )
                .unwrap();
            Ok(old)
        });
        assert!(matches!(result, Err(error) if error.kind == ErrorKind::Conflict));
        assert_eq!(service.current().unwrap().choice.base_revision(), 1);
    }

    #[test]
    fn status_and_cancel_observe_recovery_before_the_watch_notification() {
        let home = crate::tests::Home::new();
        let paths = AppearancePaths::from(&home.store());
        let service = Trials::default();
        service.set_locked(false);
        let (_peer, socket) = UnixStream::pair().unwrap();
        let ask = |command| {
            service
                .command(&paths, &Client::Shell, &socket, command)
                .map(|(reply, _)| reply)
        };
        for cancel in [true, false] {
            let shown = ask(TrialCommand::Preview {
                id: "nord".into(),
                background: None,
                connected: false,
            })
            .unwrap();
            let trial_id = shown["trial_id"].as_str().unwrap().to_owned();
            assert_eq!(ask(TrialCommand::Current {}).unwrap()["trial"]["trial_id"], trial_id);
            appearance::reset(&paths).unwrap();
            if cancel {
                assert!(ask(TrialCommand::Cancel { trial_id }).is_err());
            } else {
                assert!(ask(TrialCommand::Current {}).unwrap()["trial"].is_null());
            }
            assert!(service.current().is_none());
        }
    }

    #[test]
    fn an_unidentified_caller_can_check_for_a_trial_but_cannot_change_one() {
        let home = crate::tests::Home::new();
        let paths = AppearancePaths::from(&home.store());
        let service = Trials::default();
        service.set_locked(false);
        let (client, server) = UnixStream::pair().unwrap();
        let reply = service
            .command(
                &paths,
                &Client::Shell,
                &server,
                TrialCommand::Preview {
                    id: "nord".into(),
                    background: None,
                    connected: false,
                },
            )
            .unwrap()
            .0;
        let id = reply["trial_id"].as_str().unwrap().to_owned();
        drop((client, server));
        for refusal in [ActionError::permission_denied("No thread."), unavailable("No session.")] {
            let ask = |command| {
                let (mut client, server) = UnixStream::pair().unwrap();
                service.serve_as(server, &paths, Err(refusal.clone()), command);
                let bytes = crowbar_ipc::line::read_request_line(&mut client, 1024).unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            };
            assert_eq!(
                ask(TrialCommand::Current {}),
                serde_json::json!({"ok":true, "trial":null})
            );
            let rejected = ask(TrialCommand::Cancel { trial_id: id.clone() });
            assert_eq!(rejected["ok"], false);
            assert_eq!(rejected["error"]["kind"], refusal.kind.as_str());
            assert!(service.current().is_some());
        }
    }
}
