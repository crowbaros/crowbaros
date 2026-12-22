use super::{Service, wire};
use crate::log::Log;
use crate::store::Store;
use crowbar_protocol::lever::{HistoryPage, HistoryQuery, Reply};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

#[derive(Default)]
pub(super) struct Searches(Vec<Job>);

struct Job {
    peer: u64,
    request: u64,
    wake: UnixStream,
    result: mpsc::Receiver<Result<HistoryPage, String>>,
    resume: mpsc::Sender<UnixStream>,
    cancelled: Arc<AtomicBool>,
    next: Option<HistoryQuery>,
    waiting_for_peer: bool,
}

impl Job {
    fn spawn(peer: u64, path: PathBuf, query: HistoryQuery) -> std::io::Result<Self> {
        let (wake, signal) = UnixStream::pair()?;
        let (tx, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let request = query.request;
        let (resume, more) = mpsc::channel();
        std::thread::Builder::new().name("lever-search".into()).spawn(move || {
            let mut signal = Some(signal);
            if let Err(err) = Store::search_history(
                &path,
                &query,
                || stop.load(Ordering::Relaxed),
                |page| {
                    let paused = page.next.is_some();
                    if tx.send(Ok(page)).is_err() {
                        return false;
                    }
                    drop(signal.take());
                    if paused {
                        signal = more.recv().ok();
                    }
                    signal.is_some()
                },
            ) {
                let _ = tx.send(Err(err.to_string()));
            }
        })?;
        Ok(Self {
            peer,
            request,
            wake,
            result,
            resume,
            cancelled,
            next: None,
            waiting_for_peer: false,
        })
    }

    fn advance(&mut self) -> bool {
        let Ok((wake, signal)) = UnixStream::pair() else {
            return false;
        };
        self.wake = wake;
        self.resume.send(signal).is_ok()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn results(request: u64, page: Option<HistoryPage>) -> wire::RequestOutcome {
    wire::RequestOutcome {
        reply: Some(Reply::HistoryResults { request, page }.into()),
        ..Default::default()
    }
}

impl Searches {
    pub(super) fn fds(&self) -> impl Iterator<Item = RawFd> {
        self.0
            .iter()
            .filter(|job| !job.waiting_for_peer)
            .map(|job| job.wake.as_raw_fd())
    }

    pub(super) fn cancel(&mut self, peer: u64) {
        let Some(index) = self.0.iter().position(|job| job.peer == peer) else {
            return;
        };
        let job = &mut self.0[index];
        job.cancelled.store(true, Ordering::Relaxed);
        job.next = None;
        job.waiting_for_peer = false;
        if !matches!(job.result.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            self.0.swap_remove(index);
        }
    }

    pub(super) fn start(&mut self, peer: u64, path: PathBuf, query: HistoryQuery) -> wire::RequestOutcome {
        if query.text.trim().is_empty() {
            self.cancel(peer);
            return results(query.request, Some(HistoryPage::default()));
        }
        if let Some(job) = self.0.iter_mut().find(|job| job.peer == peer) {
            job.cancelled.store(true, Ordering::Relaxed);
            job.next = Some(query);
        } else {
            let request = query.request;
            if self.0.len() >= 4 {
                return results(request, None);
            }
            let Ok(job) = Job::spawn(peer, path, query) else {
                return results(request, None);
            };
            self.0.push(job);
        }
        wire::RequestOutcome::default()
    }
}

impl Service {
    pub(in super::super) fn collect_searches(
        &mut self,
        log: &mut Log,
        mut ready: impl FnMut(u64) -> bool,
    ) -> Vec<wire::PeerReply> {
        let mut effects = wire::Effects::default();
        for mut job in std::mem::take(&mut self.peers.searches.0) {
            let pending = job.next.is_some() || !job.cancelled.load(Ordering::Relaxed);
            job.waiting_for_peer = pending && !ready(job.peer);
            if job.waiting_for_peer {
                self.peers.searches.0.push(job);
                continue;
            }
            let page = match job.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.peers.searches.0.push(job);
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => None,
                Ok(page) => Some(page),
            };
            let peer = job.peer;
            if let Some(query) = job.next.take() {
                let path = self.recorded().history_path();
                effects.push_outcome(Some(peer), self.peers.searches.start(peer, path, query));
                continue;
            }
            if job.cancelled.load(Ordering::Relaxed) {
                continue;
            }
            let mut page = page.and_then(|result| {
                result
                    .and_then(|batch| self.recorded().recheck_history_page(batch))
                    .inspect_err(|err| wire::store_failed(log, err))
                    .ok()
            });
            if page
                .as_ref()
                .is_some_and(|batch| batch.matches.is_empty() && batch.next.is_some())
            {
                if job.advance() {
                    self.peers.searches.0.push(job);
                    continue;
                }
                page = None;
            }
            effects.push_outcome(Some(peer), results(job.request, page));
        }
        effects.replies
    }
}
