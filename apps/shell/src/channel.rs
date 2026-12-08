// SPDX-License-Identifier: MIT
//! A channel from any thread to whoever takes what it carries.

use std::sync::Arc;

/// Sends values of one kind from any thread. Whoever made the sender decides
/// what the values become, so what sends them need not know who takes them.
pub(crate) struct Sender<T>(Arc<dyn Fn(T) -> Result<(), Closed> + Send + Sync>);

/// Where a channel's values are taken.
pub(crate) type Receiver<T> = futures::channel::mpsc::UnboundedReceiver<T>;

/// The receiver has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Closed;

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: 'static> Sender<T> {
    /// Sends a value. An error once the receiver has gone.
    pub(crate) fn send(&self, value: T) -> Result<(), Closed> {
        (self.0)(value)
    }

    /// A sender of another kind of value, each of which is made into this
    /// sender's kind and sent as it is given.
    pub(crate) fn carrying<U: Into<T> + 'static>(&self) -> Sender<U> {
        let send = Arc::clone(&self.0);
        Sender(Arc::new(move |value: U| send(value.into())))
    }
}

/// A new channel. Sending a value wakes whoever waits on the receiver at
/// once.
pub(crate) fn channel<T: Send + 'static>() -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    (
        Sender(Arc::new(move |value| tx.unbounded_send(value).map_err(|_| Closed))),
        rx,
    )
}

#[cfg(test)]
mod tests {
    use super::{Closed, channel};

    #[derive(Debug, PartialEq)]
    enum Whole {
        Part(u8),
        Own,
    }

    impl From<u8> for Whole {
        fn from(part: u8) -> Self {
            Whole::Part(part)
        }
    }

    #[test]
    fn a_carrying_sender_delivers_each_value_converted_and_in_the_order_sent() {
        let (whole, mut rx) = channel::<Whole>();
        let part = whole.carrying::<u8>();
        part.send(1).unwrap();
        whole.send(Whole::Own).unwrap();
        part.clone().send(2).unwrap();
        assert_eq!(rx.try_recv().unwrap(), Whole::Part(1));
        assert_eq!(rx.try_recv().unwrap(), Whole::Own);
        assert_eq!(rx.try_recv().unwrap(), Whole::Part(2));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn sending_fails_once_the_receiver_has_gone() {
        let (whole, rx) = channel::<Whole>();
        let part = whole.carrying::<u8>();
        drop(rx);
        assert_eq!(whole.send(Whole::Own), Err(Closed));
        assert_eq!(part.send(1), Err(Closed));
    }

    #[test]
    fn the_receiver_takes_what_was_sent_and_then_ends_once_every_sender_has_gone() {
        let (whole, mut rx) = channel::<Whole>();
        let part = whole.carrying::<u8>();
        assert!(rx.try_recv().is_err_and(|err| err.is_empty()));
        whole.send(Whole::Own).unwrap();
        part.send(1).unwrap();
        drop(whole);
        part.send(2).unwrap();
        drop(part);
        assert_eq!(wait(&mut rx), Some(Whole::Own));
        assert_eq!(rx.try_recv().unwrap(), Whole::Part(1));
        assert_eq!(wait(&mut rx), Some(Whole::Part(2)));
        assert!(rx.try_recv().is_err_and(|err| !err.is_empty()));
        assert_eq!(wait(&mut rx), None);
    }

    #[test]
    fn a_value_sent_from_another_thread_wakes_the_receiver_that_waits_for_it() {
        let (whole, mut rx) = channel::<Whole>();
        let sender = std::thread::spawn(move || {
            for part in 0..100u8 {
                std::thread::sleep(std::time::Duration::from_millis(1));
                whole.send(Whole::Part(part)).unwrap();
            }
        });
        let mut taken = Vec::new();
        while let Some(value) = wait(&mut rx) {
            taken.push(value);
        }
        sender.join().unwrap();
        assert_eq!(taken, (0..100u8).map(Whole::Part).collect::<Vec<_>>());
    }

    fn wait(rx: &mut super::Receiver<Whole>) -> Option<Whole> {
        futures::executor::block_on(futures::StreamExt::next(rx))
    }
}
