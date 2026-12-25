// SPDX-License-Identifier: MIT
use std::{
    collections::VecDeque,
    sync::{
        Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Queue {
    readers: Mutex<VecDeque<ThreadId>>,
    ready: Condvar,
}

pub(super) struct Permit<'a>(&'a Queue);

pub(super) fn reserve(cancelled: &AtomicBool) -> Result<Permit<'static>, String> {
    static RENDERER: LazyLock<Queue> = LazyLock::new(Queue::default);
    RENDERER.reserve(cancelled, Duration::from_secs(20))
}

impl Queue {
    fn reserve(&self, cancelled: &AtomicBool, timeout: Duration) -> Result<Permit<'_>, String> {
        let deadline = Instant::now() + timeout;
        let id = thread::current().id();
        let mut readers = self.readers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        readers.push_back(id);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let stopped = cancelled.load(Ordering::Acquire);
            if stopped || remaining.is_zero() {
                readers.retain(|reader| *reader != id);
                self.ready.notify_all();
                return Err(if stopped {
                    "Rendering was cancelled.".into()
                } else {
                    "The renderer is busy. Try again.".into()
                });
            }
            if readers.front() == Some(&id) {
                return Ok(Permit(self));
            }
            readers = self
                .ready
                .wait_timeout(readers, remaining.min(Duration::from_millis(10)))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0
            .readers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front();
        self.0.ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_busy_renderer_releases_expired_requests_before_the_reader_finishes() {
        let queue = Queue::default();
        let flag = AtomicBool::new(false);
        let wait = Duration::from_secs(30);
        let (send, received) = mpsc::channel();
        thread::scope(|scope| {
            let active = queue.reserve(&flag, wait).unwrap();
            scope.spawn(|| {
                let result = queue.reserve(&flag, Duration::from_millis(1));
                send.send(result.is_err()).unwrap();
            });
            let timed_out = received.recv_timeout(wait);
            drop(active);
            assert_eq!(timed_out, Ok(true));
        });
        assert!(queue.readers.lock().unwrap().is_empty());
    }

    #[test]
    fn queued_readers_take_turns_in_order_and_cancel_without_waiting_for_the_active_reader() {
        let queue = Queue::default();
        let stops = [const { AtomicBool::new(false) }; 3];
        let (send, received) = mpsc::channel();
        let timeout = Duration::from_secs(60);
        thread::scope(|scope| {
            let active = queue.reserve(&AtomicBool::new(false), timeout).unwrap();
            for (index, stop) in stops.iter().enumerate() {
                let queue = &queue;
                let send = send.clone();
                scope.spawn(move || {
                    let result = queue.reserve(stop, timeout);
                    send.send((index, result.is_ok())).unwrap();
                });
                let start = Instant::now();
                while queue.readers.lock().unwrap().len() != index + 2 {
                    assert!(start.elapsed() < timeout);
                    thread::sleep(Duration::from_millis(1));
                }
            }
            stops[1].store(true, Ordering::Release);
            assert_eq!(received.recv_timeout(timeout).unwrap(), (1, false));
            drop(active);
            assert_eq!(received.recv_timeout(timeout).unwrap(), (0, true));
            assert_eq!(received.recv_timeout(timeout).unwrap(), (2, true));
        });
        assert!(queue.readers.lock().unwrap().is_empty());
    }
}
