// SPDX-License-Identifier: MIT

use crate::desktop::Notice;
use crowbar_protocol::transfer::BrowserDropStatus;
use crowbar_protocol::transfer::{
    Event, MAX_FRAME, Peer, Progress, SendOutcome, SendRecord, TransferConfig, TransferRecord, TransferStatus,
    TrustedPeer, valid_fingerprint,
};
use crowbar_transfer::{Announcement, Cancellation, ConfigStore, Discovery, Identity, now_seconds};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MAX_INCOMING: usize = 16;
const MAX_OUTGOING: usize = 2;
const MAX_SUBSCRIBERS: usize = 24;
const MAX_PENDING: usize = 8;
const MAX_FROM_ONE_ADDRESS: usize = 2;
const MAX_RECENT: usize = 64;
const MAX_PENDING_BYTES: usize = MAX_FRAME / 2;

pub(super) struct Shared {
    pub identity: Identity,
    pub store: ConfigStore,
    pub timeout: Duration,
    pub state: Mutex<State>,
}

impl Shared {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn decide(&self, id: &str, accept: bool, trust: bool) -> io::Result<()> {
        let mut state = self.lock();
        let (record, decision) = match state.jobs.get(id) {
            Some(Job {
                stage:
                    Stage::Pending {
                        record,
                        decision,
                        deadline,
                        ..
                    },
                cancel,
                ..
            }) if Instant::now() < *deadline && !cancel.is_cancelled() => (record.clone(), decision.clone()),
            _ => return Err(io::Error::other("This request is no longer pending.")),
        };
        if !accept {
            state.cancel(id)?;
            return Ok(());
        }
        if trust {
            if !record.verified {
                return Err(io::Error::other(
                    "The sender did not prove its certificate. Accept once without trusting it.",
                ));
            }
            let peer = TrustedPeer {
                alias: record.sender,
                model: record.model,
                fingerprint: record.fingerprint,
                trusted_at: now_seconds(),
            };
            let mut config = state.config.clone();
            pin(&mut config, peer);
            self.store.save(&config).map_err(io::Error::other)?;
            state.configure(config);
        }
        let destination = PathBuf::from(&state.config.download_dir);
        let progress = Progress {
            id: id.into(),
            total: Some(record.total_bytes),
            ..Progress::default()
        };
        if let Some(job) = state.jobs.get_mut(id) {
            job.stage = Stage::Active(progress);
        }
        if decision.send(destination).is_err() {
            state.cancel(id)?;
            return Err(io::Error::other("The sender disconnected."));
        }
        state.broadcast(Event::TransferStarted {
            id: id.into(),
            sending: false,
        });
        Ok(())
    }
}

pub(super) fn pin(config: &mut TransferConfig, mut peer: TrustedPeer) {
    peer.fingerprint.make_ascii_uppercase();
    config
        .trusted_peers
        .retain(|known| !known.fingerprint.eq_ignore_ascii_case(&peer.fingerprint));
    config.trusted_peers.push(peer);
}

enum Stage {
    Pending {
        record: TransferRecord,
        decision: SyncSender<PathBuf>,
        deadline: Instant,
        source: IpAddr,
    },
    Active(Progress),
}

struct Job {
    stage: Stage,
    cancel: Cancellation,
    target: Option<Peer>,
    notify: bool,
    last_update: Option<Instant>,
}

pub(super) enum Admission {
    Ready(PathBuf),
    Review(mpsc::Receiver<PathBuf>),
}

pub(super) struct State {
    pub config: TransferConfig,
    peers: Discovery,
    jobs: BTreeMap<String, Job>,
    recent: VecDeque<TransferRecord>,
    outgoing: VecDeque<SendRecord>,
    pub(super) browser_drop: BrowserDropStatus,
    browser_updates: BTreeMap<String, Event>,
    listeners: BTreeMap<RawFd, SyncSender<Arc<Event>>>,
    desktop: SyncSender<Notice>,
}

impl State {
    pub(super) fn new(config: TransferConfig, desktop: SyncSender<Notice>) -> Self {
        Self {
            config,
            desktop,
            peers: Discovery::new(),
            jobs: BTreeMap::new(),
            recent: VecDeque::new(),
            outgoing: VecDeque::new(),
            browser_drop: BrowserDropStatus::default(),
            browser_updates: BTreeMap::new(),
            listeners: BTreeMap::new(),
        }
    }

    pub(super) fn subscribe(&mut self, stream: &UnixStream) -> Option<mpsc::Receiver<Arc<Event>>> {
        if self.listeners.len() >= MAX_SUBSCRIBERS {
            return None;
        }
        let (sender, receiver) = mpsc::sync_channel(32);
        self.listeners.insert(stream.as_raw_fd(), sender);
        Some(receiver)
    }

    pub(super) fn unsubscribe(&mut self, stream: &UnixStream) {
        self.listeners.remove(&stream.as_raw_fd());
    }

    fn broadcast(&mut self, event: Event) {
        let event = Arc::new(event);
        self.listeners
            .retain(|_, listener| listener.try_send(Arc::clone(&event)).is_ok());
    }

    pub(super) fn configure(&mut self, config: TransferConfig) {
        self.config = config;
        if !self.config.discoverable {
            self.peers = Discovery::new();
            for id in self.jobs.keys().cloned().collect::<Vec<_>>() {
                let _ = self.cancel(&id);
            }
        }
        self.broadcast(Event::ConfigChanged {
            config: self.config.clone(),
        });
    }

    pub(super) fn status(&self) -> TransferStatus {
        let mut status = TransferStatus {
            config: self.config.clone(),
            browser_drop: self.browser_drop,
            ..TransferStatus::default()
        };
        for job in self.jobs.values() {
            match &job.stage {
                Stage::Active(progress) => status.active.push(progress.clone()),
                Stage::Pending { record, .. } => status.pending.push(record.clone()),
            }
        }
        status.pending.sort_by_key(|record| record.timestamp);
        let mut available = MAX_FRAME.saturating_sub(encoded_size(&status) + 128);
        for record in &self.outgoing {
            let Some(left) = available.checked_sub(encoded_size(record) + 1) else {
                break;
            };
            status.outgoing.push(record.clone());
            available = left;
        }
        for record in &self.recent {
            let Some(left) = available.checked_sub(encoded_size(record) + 1) else {
                break;
            };
            status.recent.push(record.clone());
            available = left;
        }
        status
    }

    pub(super) fn recent(&self) -> Vec<TransferRecord> {
        self.recent.iter().cloned().collect()
    }

    fn remember(&mut self, transfer: &TransferRecord) {
        self.recent.push_front(transfer.clone());
        self.recent.truncate(MAX_RECENT);
        while !self.recent.is_empty() && encoded_size(&self.recent) + 128 > MAX_FRAME {
            self.recent.pop_back();
        }
    }

    pub(super) fn browser_status(&mut self, status: BrowserDropStatus) {
        self.browser_drop = status;
        if !status.active {
            self.browser_updates.clear();
        }
        self.broadcast(Event::BrowserDropChanged { status });
    }

    pub(super) fn browser_progress(&mut self, id: String, name: String, received: u64, total: u64) {
        let update = Event::BrowserProgress {
            id: id.clone(),
            name,
            received,
            total,
        };
        if received == 0 || received == total {
            self.browser_updates.remove(&id);
            self.broadcast(update);
        } else {
            self.browser_updates.insert(id, update);
        }
    }

    pub(super) fn flush_browser_progress(&mut self) {
        for event in std::mem::take(&mut self.browser_updates).into_values() {
            self.broadcast(event);
        }
    }

    pub(super) fn browser_received(&mut self, transfer: TransferRecord) {
        self.browser_updates.remove(&transfer.id);
        self.remember(&transfer);
        self.broadcast(Event::TransferCompleted { transfer });
    }

    pub(super) fn browser_failed(&mut self, id: String, message: String) {
        self.browser_updates.remove(&id);
        self.broadcast(Event::TransferFailed { id, message });
    }

    pub(super) fn devices(&mut self) -> Vec<Peer> {
        let mut devices = self.peers.peers(now_seconds());
        for peer in &mut devices {
            peer.trusted = self.config.trusts(&peer.fingerprint);
        }
        devices
    }

    pub(super) fn discover(&mut self, address: SocketAddr, announcement: Announcement, verified: bool) -> Option<Peer> {
        if !self.config.discoverable {
            return None;
        }
        let mut peer = self.peers.record(address, announcement, now_seconds(), verified).ok()?;
        peer.trusted = self.config.trusts(&peer.fingerprint);
        self.broadcast(Event::Discovered { peer: peer.clone() });
        Some(peer)
    }

    pub(super) fn select(&mut self, selector: &str) -> io::Result<Peer> {
        let devices = self.devices();
        if valid_fingerprint(selector) {
            return devices
                .into_iter()
                .find(|peer| peer.fingerprint.eq_ignore_ascii_case(selector))
                .ok_or_else(|| io::Error::other("No nearby device has that fingerprint."));
        }
        let mut aliases = devices.into_iter().filter(|peer| peer.alias == selector);
        let device = aliases
            .next()
            .ok_or_else(|| io::Error::other("No such nearby device."))?;
        if aliases.next().is_some() {
            return Err(io::Error::other(
                "Several devices share that name. Choose a fingerprint.",
            ));
        }
        let mut known = self
            .config
            .trusted_peers
            .iter()
            .filter(|peer| peer.alias == selector)
            .peekable();
        if known.peek().is_some() && !known.any(|peer| peer.fingerprint.eq_ignore_ascii_case(&device.fingerprint)) {
            return Err(io::Error::other(
                "A trusted device has this name with another fingerprint. Choose a fingerprint.",
            ));
        }
        Ok(device)
    }

    pub(super) fn outgoing(&mut self, id: String, target: &Peer, cancel: Cancellation) -> io::Result<()> {
        if self.jobs.values().filter(|job| job.target.is_some()).count() >= MAX_OUTGOING {
            return Err(io::Error::other("Two transfers are already sending."));
        }
        let stage = Stage::Active(Progress {
            id: id.clone(),
            sending: true,
            ..Progress::default()
        });
        self.jobs.insert(
            id.clone(),
            Job {
                stage,
                cancel,
                target: Some(target.clone()),
                notify: false,
                last_update: None,
            },
        );
        self.broadcast(Event::TransferStarted { id, sending: true });
        Ok(())
    }

    pub(super) fn incoming(
        &mut self,
        record: &TransferRecord,
        source: IpAddr,
        cancel: &Cancellation,
        timeout: Duration,
    ) -> Option<Admission> {
        if !self.config.discoverable
            || self.jobs.values().filter(|job| job.target.is_none()).count() >= MAX_INCOMING
            || cancel.is_cancelled()
        {
            return None;
        }
        let id = record.id.clone();
        let trusted = record.verified && self.config.trusts(&record.fingerprint);
        let (stage, admission, event) = if trusted {
            let progress = Progress {
                id: id.clone(),
                total: Some(record.total_bytes),
                ..Progress::default()
            };
            (
                Stage::Active(progress),
                Admission::Ready(self.config.download_dir.clone().into()),
                Event::TransferStarted {
                    id: id.clone(),
                    sending: false,
                },
            )
        } else {
            let pending: Vec<_> = self
                .jobs
                .values()
                .filter_map(|job| match &job.stage {
                    Stage::Pending { source, record, .. } => Some((source, record)),
                    Stage::Active(_) => None,
                })
                .collect();
            if pending.len() >= MAX_PENDING
                || pending.iter().filter(|(address, _)| **address == source).count() >= MAX_FROM_ONE_ADDRESS
                || encoded_size(&pending) + encoded_size(record) > MAX_PENDING_BYTES
            {
                return None;
            }
            let (decision, receive) = mpsc::sync_channel(1);
            let stage = Stage::Pending {
                record: record.clone(),
                decision,
                deadline: Instant::now() + timeout,
                source,
            };
            if pending.is_empty() {
                let _ = self.desktop.try_send(Notice::Review);
            }
            (
                stage,
                Admission::Review(receive),
                Event::TransferPending {
                    transfer: record.clone(),
                },
            )
        };
        self.jobs.insert(
            id,
            Job {
                stage,
                cancel: cancel.clone(),
                target: None,
                notify: trusted,
                last_update: None,
            },
        );
        self.broadcast(event);
        Some(admission)
    }

    pub(super) fn cancel(&mut self, id: &str) -> io::Result<()> {
        let job = self
            .jobs
            .remove(id)
            .ok_or_else(|| io::Error::other("Transfer no longer active."))?;
        job.cancel.cancel();
        if let Some(peer) = job.target {
            self.finish_send(id, peer, SendOutcome::Cancelled);
        }
        self.broadcast(Event::TransferCancelled { id: id.into() });
        Ok(())
    }

    fn finish_send(&mut self, id: &str, peer: Peer, outcome: SendOutcome) {
        self.outgoing.push_front(SendRecord {
            id: id.to_owned(),
            alias: peer.alias,
            fingerprint: peer.fingerprint,
            timestamp: now_seconds(),
            outcome,
        });
        self.outgoing.truncate(MAX_RECENT);
        while !self.outgoing.is_empty() && encoded_size(&self.outgoing) > MAX_FRAME / 8 {
            self.outgoing.pop_back();
        }
    }

    pub(super) fn report(&mut self, event: Event) {
        match &event {
            Event::TransferProgress { id, received, total } => {
                let Some(Job {
                    stage: Stage::Active(progress),
                    last_update,
                    ..
                }) = self.jobs.get_mut(id)
                else {
                    return;
                };
                if *received < progress.received {
                    return;
                }
                progress.received = *received;
                progress.total = *total;
                if *total != Some(*received)
                    && last_update.is_some_and(|time| time.elapsed() < Duration::from_millis(80))
                {
                    return;
                }
                *last_update = Some(Instant::now());
            }
            Event::TransferCompleted { transfer } => {
                let Some(job) = self.jobs.remove(&transfer.id) else {
                    return;
                };
                if let Some(peer) = job.target {
                    self.finish_send(&transfer.id, peer, SendOutcome::Completed);
                } else if matches!(job.stage, Stage::Active(_)) {
                    if job.notify {
                        let _ = self.desktop.try_send(Notice::Received(transfer.sender.clone()));
                    }
                    self.remember(transfer);
                }
            }
            Event::TransferFailed { id, .. } | Event::TransferCancelled { id } => {
                let Some(job) = self.jobs.remove(id) else {
                    return;
                };
                if let Some(peer) = job.target {
                    let outcome = if let Event::TransferFailed { message, .. } = &event {
                        SendOutcome::Failed {
                            message: message[..message.floor_char_boundary(1024)].to_string(),
                        }
                    } else {
                        SendOutcome::Cancelled
                    };
                    self.finish_send(id, peer, outcome);
                }
            }
            _ => return,
        }
        self.broadcast(event);
    }
}

fn encoded_size(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(MAX_FRAME, |bytes| bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::transfer::{MAX_TEXT, Reply, write_reply};

    #[test]
    fn requests_waiting_for_review_leave_room_for_other_senders_and_the_person() {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        config.discoverable = true;
        let mut state = State::new(config, mpsc::sync_channel(1).0);
        let source = SocketAddr::from(([192, 0, 2, 1], 53317));
        let target = state
            .discover(
                source,
                Announcement::local("Phone", &"b".repeat(64), source.port()),
                false,
            )
            .unwrap();
        let admit = |state: &mut State, index: usize, source: IpAddr| {
            let record = TransferRecord {
                id: format!("offer-{index}"),
                ..TransferRecord::default()
            };
            state.incoming(&record, source, &Cancellation::default(), Duration::from_secs(20))
        };
        for index in 0..=MAX_FROM_ONE_ADDRESS {
            assert_eq!(
                admit(&mut state, index, source.ip()).is_some(),
                index < MAX_FROM_ONE_ADDRESS
            );
        }
        for index in MAX_FROM_ONE_ADDRESS..=MAX_PENDING {
            let address = IpAddr::from([192, 0, 2, u8::try_from(index + 1).unwrap()]);
            assert_eq!(admit(&mut state, index, address).is_some(), index < MAX_PENDING);
        }
        assert_eq!(state.status().pending.len(), MAX_PENDING);
        for index in 0..=MAX_OUTGOING {
            assert_eq!(
                state
                    .outgoing(format!("send-{index}"), &target, Cancellation::default())
                    .is_ok(),
                index < MAX_OUTGOING
            );
        }
        state.cancel("offer-0").unwrap();
        assert!(admit(&mut state, 99, source.ip()).is_some());
    }

    #[test]
    fn first_event_identifies_a_send_before_any_progress_or_status_refresh() {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        config.discoverable = true;
        let mut state = State::new(config, mpsc::sync_channel(1).0);
        let source = SocketAddr::from(([192, 0, 2, 1], 53317));
        let peer = state
            .discover(
                source,
                Announcement::local("Phone", &"b".repeat(64), source.port()),
                false,
            )
            .unwrap();
        let (stream, _reader) = UnixStream::pair().unwrap();
        let events = state.subscribe(&stream).unwrap();
        state.outgoing("file".into(), &peer, Cancellation::default()).unwrap();
        let start = serde_json::to_value(&*events.try_recv().unwrap()).unwrap();
        assert_eq!(start["kind"], "transfer_started");
        assert_eq!(start["id"], "file");
        assert_eq!(start["sending"], true);
    }

    #[test]
    fn finished_sends_are_bounded_and_newest_first_even_when_errors_are_large() {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        config.discoverable = true;
        let mut state = State::new(config, mpsc::sync_channel(1).0);
        let source = SocketAddr::from(([192, 0, 2, 1], 53317));
        let peer = state
            .discover(
                source,
                Announcement::local("Phone", &"b".repeat(64), source.port()),
                false,
            )
            .unwrap();
        for index in 0..=MAX_RECENT {
            state
                .outgoing(index.to_string(), &peer, Cancellation::default())
                .unwrap();
            state.report(Event::TransferFailed {
                id: index.to_string(),
                message: "\u{1}".repeat(1023) + "雪",
            });
        }
        let status = state.status();
        assert!(status.outgoing.len() < MAX_RECENT);
        assert_eq!(status.outgoing[0].id, MAX_RECENT.to_string());
        assert!(matches!(&status.outgoing[0].outcome, SendOutcome::Failed { message } if message.len() == 1023));
        write_reply(&mut io::sink(), &Reply::Status { status }).unwrap();
    }

    #[test]
    fn a_trusted_alias_cannot_be_used_to_send_to_a_replacement_key() {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        config.discoverable = true;
        let alias = "Phone";
        let mut state = State::new(config, mpsc::sync_channel(1).0);
        let source = SocketAddr::from(([127, 0, 0, 1], 53317));
        let alternate = "b".repeat(64);
        state
            .discover(source, Announcement::local(alias, &alternate, source.port()), false)
            .unwrap();
        assert_eq!(state.select(alias).unwrap().fingerprint, alternate.to_uppercase());
        let saved = TrustedPeer {
            fingerprint: "a".repeat(64),
            alias: alias.into(),
            ..TrustedPeer::default()
        };
        pin(&mut state.config, saved.clone());
        assert!(state.select(alias).is_err());
        assert_eq!(state.select(&alternate).unwrap().alias, alias);
        state
            .discover(
                source,
                Announcement::local(alias, &saved.fingerprint, source.port()),
                false,
            )
            .unwrap();
        assert!(state.select(alias).is_err());
        assert!(state.select(&saved.fingerprint).unwrap().trusted);
    }

    #[test]
    fn a_fingerprint_never_selects_a_device_by_its_alias() {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        config.discoverable = true;
        let mut state = State::new(config, mpsc::sync_channel(1).0);
        let selector = "a".repeat(64);
        let source = SocketAddr::from(([127, 0, 0, 1], 53317));
        let alias = Announcement::local(&selector, &"b".repeat(64), source.port());
        state.discover(source, alias, false).unwrap();
        assert!(state.select(&selector).is_err());
        let peer = Announcement::local("Phone", &selector, source.port());
        state.discover(source, peer, false).unwrap();
        assert_eq!(state.select(&selector).unwrap().alias, "Phone");
    }

    #[test]
    fn subscriptions_end_independently_even_during_a_quiet_period() {
        let mut state = State::new(TransferConfig::default(), mpsc::sync_channel(1).0);
        let (one, two) = UnixStream::pair().unwrap();
        let first = state.subscribe(&one).unwrap();
        let second = state.subscribe(&two).unwrap();
        state.unsubscribe(&one);
        drop(one);
        assert!(matches!(first.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        state.configure(TransferConfig::with_defaults("Desk", "/downloads"));
        assert!(matches!(&*second.try_recv().unwrap(), Event::ConfigChanged { .. }));
        for _ in 0..33 {
            state.broadcast(Event::TransferStarted {
                id: "item".into(),
                sending: false,
            });
        }
        assert!(state.listeners.is_empty());
    }

    #[test]
    fn the_ring_and_snapshot_remain_serializable_for_maximally_escaped_messages() {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        config.discoverable = true;
        let fingerprint = "a".repeat(64);
        pin(
            &mut config,
            TrustedPeer {
                fingerprint: fingerprint.clone(),
                ..TrustedPeer::default()
            },
        );
        let mut state = State::new(config, mpsc::sync_channel(1).0);
        for index in 0..70 {
            let transfer = TransferRecord {
                id: index.to_string(),
                verified: true,
                fingerprint: fingerprint.clone(),
                text: Some(if index < 65 {
                    "short".into()
                } else {
                    "\u{1}".repeat(MAX_TEXT)
                }),
                ..TransferRecord::default()
            };
            let offer = state.incoming(
                &transfer,
                [127, 0, 0, 1].into(),
                &Cancellation::default(),
                Duration::from_secs(1),
            );
            assert!(matches!(offer, Some(Admission::Ready(_))));
            state.report(Event::TransferCompleted { transfer });
            if index == 64 {
                assert_eq!(state.recent.len(), MAX_RECENT);
            }
        }
        for index in 0..3 {
            let offer = TransferRecord {
                id: index.to_string(),
                text: Some("\u{1}".repeat(MAX_TEXT)),
                ..TransferRecord::default()
            };
            let admission = state.incoming(
                &offer,
                [127, 0, 0, index + 1].into(),
                &Cancellation::default(),
                Duration::from_secs(1),
            );
            assert_eq!(admission.is_some(), index < 2);
        }
        let status = state.status();
        assert_eq!(status.pending.len(), 2);
        assert_eq!(status.recent[0].id, "69");
        assert!(status.recent.len() < state.recent.len());
        write_reply(&mut io::sink(), &Reply::Status { status }).unwrap();
        write_reply(&mut io::sink(), &Reply::Recent { items: state.recent() }).unwrap();
    }
}
