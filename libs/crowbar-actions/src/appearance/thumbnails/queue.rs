// SPDX-License-Identifier: MIT

use super::ThumbnailRequest;
use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    future::poll_fn,
    hash::Hash,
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

fn start<T: Send + 'static, R: Clone + Eq + Hash + Send + 'static>(
    workers: usize,
    make: impl Fn(&R, &dyn Fn() -> bool) -> T + Send + Sync + 'static,
) -> (ThumbnailQueue<T, R>, ThumbnailArrivals<T, R>) {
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

type Make<T, R> = Box<dyn Fn(&R, &dyn Fn() -> bool) -> T + Send + Sync>;

struct Shared<T, R> {
    make: Make<T, R>,
    limit: usize,
    state: Mutex<State<T, R>>,
}

struct State<T, R> {
    wanted: HashSet<R>,
    waiting: VecDeque<R>,
    running: Vec<(u64, R)>,
    ready: VecDeque<(R, T)>,
    started: u64,
    workers: usize,
    closed: bool,
    waker: Option<Waker>,
}

/// Asks for a view's pictures. Dropping it ends the arrivals.
pub struct ThumbnailQueue<T, R = ThumbnailRequest>(Arc<Shared<T, R>>);

/// The finished pictures of one [`ThumbnailQueue`]. Dropping it stops the work.
pub struct ThumbnailArrivals<T, R = ThumbnailRequest>(Arc<Shared<T, R>>);

impl<T: Send + 'static, R: Clone + Eq + Hash + Send + 'static> ThumbnailQueue<T, R> {
    /// `make` can ask whether its picture is still wanted. One it gives up on is made anew if it is
    /// wanted again by then.
    pub(in crate::appearance) fn start(
        workers: usize,
        make: impl Fn(&R, &dyn Fn() -> bool) -> T + Send + Sync + 'static,
    ) -> (Self, ThumbnailArrivals<T, R>) {
        start(workers, make)
    }

    /// Ask for exactly these pictures, the first ones first. Anything asked for before and not
    /// named again is dropped, and a picture that is already on its way is not started twice.
    /// Call it as often as the view changes, with the pictures it does not have yet.
    pub fn show(&self, pictures: impl IntoIterator<Item = R>) {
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

impl<T, R> ThumbnailArrivals<T, R> {
    /// Wait for the next picture. Returns `None` once the queue is gone. Any executor can poll it.
    pub async fn next(&mut self) -> Option<(R, T)> {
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

impl<T, R: Clone + Eq + Hash> Shared<T, R> {
    fn work(&self) {
        let mut state = self.state();
        while let Some(request) = state.waiting.pop_front() {
            state.started += 1;
            let id = state.started;
            state.running.push((id, request.clone()));
            drop(state);
            let given_up = Cell::new(false);
            let made = (self.make)(&request, &|| {
                let state = self.state();
                let unwanted = state.closed || !state.wanted.contains(&request);
                given_up.set(given_up.get() || unwanted);
                unwanted
            });
            state = self.state();
            let Some(index) = state.running.iter().position(|(running, _)| *running == id) else {
                continue;
            };
            state.running.swap_remove(index);
            if given_up.get() && !state.closed && state.wanted.contains(&request) {
                state.waiting.push_front(request);
            } else if state.wanted.contains(&request) {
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
}

impl<T, R> Shared<T, R> {
    fn state(&self) -> MutexGuard<'_, State<T, R>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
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

impl<T, R> Drop for ThumbnailQueue<T, R> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl<T, R> Drop for ThumbnailArrivals<T, R> {
    fn drop(&mut self) {
        self.0.close();
    }
}
