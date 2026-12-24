// SPDX-License-Identifier: MIT

use super::ThumbnailRequest;
use std::{
    collections::{HashSet, VecDeque},
    future::poll_fn,
    num::NonZero,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Poll, Waker},
    thread,
};

const MAX_WORKERS: usize = 8;

pub(super) fn workers() -> usize {
    let cores = thread::available_parallelism().map_or(1, NonZero::get);
    cores.saturating_sub(1).clamp(1, MAX_WORKERS)
}

pub(super) fn start<T: Send + 'static>(
    workers: usize,
    make: impl Fn(&ThumbnailRequest) -> T + Send + Sync + 'static,
) -> (ThumbnailQueue<T>, ThumbnailArrivals<T>) {
    let shared = Arc::new(Shared {
        make: Box::new(make),
        limit: workers,
        state: Mutex::new(State {
            wanted: HashSet::new(),
            waiting: VecDeque::new(),
            running: Vec::new(),
            ready: VecDeque::new(),
            started: 0,
            workers: 0,
            closed: false,
            waker: None,
        }),
    });
    (ThumbnailQueue(shared.clone()), ThumbnailArrivals(shared))
}

struct Shared<T> {
    make: Box<dyn Fn(&ThumbnailRequest) -> T + Send + Sync>,
    limit: usize,
    state: Mutex<State<T>>,
}

struct State<T> {
    wanted: HashSet<ThumbnailRequest>,
    waiting: VecDeque<ThumbnailRequest>,
    running: Vec<(u64, ThumbnailRequest)>,
    ready: VecDeque<(ThumbnailRequest, T)>,
    started: u64,
    workers: usize,
    closed: bool,
    waker: Option<Waker>,
}

/// Asks for a view's pictures. Dropping it ends the arrivals.
pub struct ThumbnailQueue<T>(Arc<Shared<T>>);

/// The finished pictures of one [`ThumbnailQueue`]. Dropping it stops the work.
pub struct ThumbnailArrivals<T>(Arc<Shared<T>>);

impl<T: Send + 'static> ThumbnailQueue<T> {
    /// Ask for exactly these pictures, the first ones first. Anything asked for before and not
    /// named again is dropped, and a picture that is already on its way is not started twice.
    /// Call it as often as the view changes, with the pictures it does not have yet.
    pub fn show(&self, pictures: impl IntoIterator<Item = ThumbnailRequest>) {
        let mut state = self.0.state();
        if state.closed {
            return;
        }
        let mut wanted = HashSet::new();
        let mut waiting = VecDeque::new();
        for request in pictures {
            if wanted.contains(&request) {
                continue;
            }
            wanted.insert(request.clone());
            let started = state.running.iter().any(|(_, running)| *running == request)
                || state.ready.iter().any(|(ready, _)| *ready == request);
            if !started {
                waiting.push_back(request);
            }
        }
        state.ready.retain(|(request, _)| wanted.contains(request));
        state.wanted = wanted;
        state.waiting = waiting;
        while state.workers < self.0.limit.min(state.running.len() + state.waiting.len()) {
            let shared = self.0.clone();
            let worker = thread::Builder::new().name("thumbnails".into());
            if worker.spawn(move || shared.work()).is_err() {
                break;
            }
            state.workers += 1;
        }
    }

    /// Forget every request, even a running one, after the files may have changed.
    pub fn restart(&self) {
        let mut state = self.0.state();
        state.wanted.clear();
        state.waiting.clear();
        state.running.clear();
        state.ready.clear();
    }
}

impl<T> ThumbnailArrivals<T> {
    /// Wait for the next picture. Returns `None` once the queue is gone. Any executor can poll it.
    pub async fn next(&mut self) -> Option<(ThumbnailRequest, T)> {
        poll_fn(|context| {
            let mut state = self.0.state();
            if state.closed {
                return Poll::Ready(None);
            }
            if let Some(arrived) = state.ready.pop_front() {
                return Poll::Ready(Some(arrived));
            }
            state.waker = Some(context.waker().clone());
            Poll::Pending
        })
        .await
    }
}

impl<T> Shared<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self) {
        let mut state = self.state();
        while let Some(request) = state.waiting.pop_front() {
            state.started += 1;
            let id = state.started;
            state.running.push((id, request.clone()));
            drop(state);
            let made = (self.make)(&request);
            state = self.state();
            let Some(index) = state.running.iter().position(|(running, _)| *running == id) else {
                continue;
            };
            state.running.swap_remove(index);
            if state.wanted.contains(&request) {
                state.ready.push_back((request, made));
                if let Some(waker) = state.waker.take() {
                    drop(state);
                    waker.wake();
                    state = self.state();
                }
            }
        }
        state.workers -= 1;
    }

    fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.waiting.clear();
        state.ready.clear();
        if let Some(waker) = state.waker.take() {
            drop(state);
            waker.wake();
        }
    }
}

impl<T> Drop for ThumbnailQueue<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl<T> Drop for ThumbnailArrivals<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}
