use super::{Service, wire};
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
    result: mpsc::Receiver<Option<HistoryPage>>,
    cancelled: Arc<AtomicBool>,
    next: Option<HistoryQuery>,
}

impl Job {
    fn spawn(peer: u64, path: PathBuf, query: HistoryQuery) -> std::io::Result<Self> {
        let (wake, signal) = UnixStream::pair()?;
        let (tx, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let request = query.request;
        std::thread::Builder::new().name("lever-search".into()).spawn(move || {
            let _ = tx.send(Store::search_history(&path, &query, || stop.load(Ordering::Relaxed)).ok());
            drop(signal);
        })?;
        Ok(Self {
            peer,
            request,
            wake,
            result,
            cancelled,
            next: None,
        })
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
        self.0.iter().map(|job| job.wake.as_raw_fd())
    }

    pub(super) fn cancel(&mut self, peer: u64) {
        if let Some(job) = self.0.iter_mut().find(|job| job.peer == peer) {
            job.cancelled.store(true, Ordering::Relaxed);
            job.next = None;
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
    pub(in super::super) fn collect_searches(&mut self, effects: &mut wire::Effects) {
        let mut ready = Vec::new();
        self.peers.searches.0.retain_mut(|job| {
            let page = match job.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => None,
                Ok(page) => page,
            };
            if !job.cancelled.load(Ordering::Relaxed) || job.next.is_some() {
                ready.push((job.peer, job.request, page, job.next.take()));
            }
            false
        });
        for (peer, request, mut page, next) in ready {
            let outcome = if let Some(query) = next {
                let path = self.recorded().history_path();
                self.peers.searches.start(peer, path, query)
            } else {
                if let Some(page) = &mut page {
                    let record = self.recorded();
                    page.matches.retain(|hit| record.history_link_visible(&hit.link));
                }
                results(request, page)
            };
            effects.push_outcome(Some(peer), outcome);
        }
    }
}
