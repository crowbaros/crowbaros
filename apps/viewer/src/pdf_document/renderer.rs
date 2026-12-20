// SPDX-License-Identifier: MIT
use super::source::CANCELLED;
use std::{
    collections::VecDeque,
    sync::{
        Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, ThreadId},
    time::Duration,
};

#[derive(Default)]
struct Queue {
    readers: Mutex<VecDeque<ThreadId>>,
    ready: Condvar,
}

pub(super) struct Permit<'a>(&'a Queue);

pub(super) fn reserve(cancelled: &AtomicBool) -> Result<Permit<'static>, String> {
    static RENDERER: LazyLock<Queue> = LazyLock::new(Queue::default);
    RENDERER.reserve(cancelled)
}

impl Queue {
    fn reserve(&self, cancelled: &AtomicBool) -> Result<Permit<'_>, String> {
        let id = thread::current().id();
        let mut readers = self.readers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        readers.push_back(id);
        loop {
            if cancelled.load(Ordering::Acquire) {
                readers.retain(|reader| *reader != id);
                self.ready.notify_all();
                return Err(CANCELLED.into());
            }
            if readers.front() == Some(&id) {
                return Ok(Permit(self));
            }
            readers = self
                .ready
                .wait_timeout(readers, Duration::from_millis(10))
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
    use std::{sync::mpsc, time::Instant};

    #[test]
    fn queued_readers_take_turns_in_order_and_cancel_without_waiting_for_the_active_reader() {
        let queue = Queue::default();
        let stops = [const { AtomicBool::new(false) }; 3];
        let (send, received) = mpsc::channel();
        let timeout = Duration::from_secs(3);
        thread::scope(|scope| {
            let active = queue.reserve(&AtomicBool::new(false)).unwrap();
            for (index, stop) in stops.iter().enumerate() {
                let queue = &queue;
                let send = send.clone();
                scope.spawn(move || {
                    let result = queue.reserve(stop);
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
