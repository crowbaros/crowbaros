//! The bridge's own thread (#530). It reads the accessibility bus, which an
//! app may answer slowly, away from Lever's poll loop, and wakes the loop
//! through a pipe when it has something for Fulcrum.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    os::fd::{AsRawFd, OwnedFd, RawFd},
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use rustix::{
    io::{read, write},
    pipe::{PipeFlags, pipe_with},
};

use super::bridge::{BridgeCore, Bus, Output, Watch};

/// What the bridge's thread is told.
#[derive(Debug)]
pub enum Command {
    /// Fulcrum wants this window's tree, or told of its new title or size.
    Watch(Watch),
    /// Fulcrum dropped this window's tree.
    Unwatch(String),
    /// Fulcrum went, and every tree with it.
    Clear,
    /// The app with this bus name changed.
    Changed(String),
    /// Lever is done with the bridge.
    Stop,
}

/// Makes the bus the bridge reads, given where its events go.
pub type BusFactory = Box<dyn Fn(Sender<Command>) -> Result<Box<dyn Bus + Send>, String> + Send>;

/// How long a burst of changes is let settle before the bridge reads again.
const SETTLE: Duration = Duration::from_millis(150);
/// How often every watched window is read again, for a change no event told.
const REREAD: Duration = Duration::from_secs(5);

/// Lever's end of the bridge's thread.
pub struct BridgeHandle {
    tx: Option<Sender<Command>>,
    out: Arc<Mutex<VecDeque<Output>>>,
    wake_read: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

impl BridgeHandle {
    /// Starts the bridge's thread. With no factory, as in Lever's tests,
    /// every window is said to have no tree.
    pub fn start(factory: Option<BusFactory>) -> Result<Self, String> {
        let (wake_read, wake_write) =
            pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).map_err(|e| format!("tree bridge wake pipe: {e}"))?;
        let (tx, rx) = mpsc::channel::<Command>();
        let out: Arc<Mutex<VecDeque<Output>>> = Arc::default();
        let out_bg = Arc::clone(&out);
        let events_tx = tx.clone();
        let thread = std::thread::Builder::new()
            .name("lever-tree-bridge".into())
            .spawn(move || {
                let push = |outputs: Vec<Output>| {
                    if outputs.is_empty() {
                        return;
                    }
                    if let Ok(mut queue) = out_bg.lock() {
                        queue.extend(outputs);
                    }
                    let _ = write(&wake_write, &[1u8]);
                };
                run(factory, &rx, &events_tx, push);
            })
            .map_err(|e| format!("tree bridge thread: {e}"))?;
        Ok(Self {
            tx: Some(tx),
            out,
            wake_read,
            thread: Some(thread),
        })
    }

    pub fn fd(&self) -> RawFd {
        self.wake_read.as_raw_fd()
    }

    pub fn send(&self, command: Command) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(command);
        }
    }

    /// What the bridge has for Fulcrum.
    pub fn drain(&self) -> Vec<Output> {
        let mut buf = [0u8; 64];
        while matches!(read(&self.wake_read, &mut buf), Ok(n) if n > 0) {}
        let mut queue = self.out.lock().unwrap_or_else(|p| p.into_inner());
        queue.drain(..).collect()
    }
}

impl Drop for BridgeHandle {
    fn drop(&mut self) {
        // The thread ends at its next command, after any read it is in. It
        // is not waited for: an app may hold a read for a moment.
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Command::Stop);
        }
        drop(self.thread.take());
    }
}

/// The bridge's loop: one command at a time, changes settled before they are
/// read, every watched window read again now and then.
fn run(
    factory: Option<BusFactory>,
    rx: &mpsc::Receiver<Command>,
    events: &Sender<Command>,
    push: impl Fn(Vec<Output>),
) {
    let mut core: Option<BridgeCore<Box<dyn Bus + Send>>> = None;
    // What Fulcrum watches, to watch again on a new connection.
    let mut watches: BTreeMap<String, Watch> = BTreeMap::new();
    let mut changed: BTreeSet<String> = BTreeSet::new();
    let mut settle_until: Option<Instant> = None;
    let mut last_reread = Instant::now();
    loop {
        let wait = settle_until
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or(REREAD);
        match rx.recv_timeout(wait) {
            Ok(Command::Watch(watch)) => {
                watches.insert(watch.window_id.clone(), watch.clone());
                if core.is_none() {
                    match connect(factory.as_ref(), events) {
                        Ok(bus) => core = Some(BridgeCore::new(bus)),
                        Err(message) => {
                            push(vec![Output::Unavailable {
                                window_id: watch.window_id,
                                message,
                            }]);
                            continue;
                        }
                    }
                }
                let outputs = core.as_mut().expect("connected").watch(watch);
                push(outputs);
            }
            Ok(Command::Unwatch(window_id)) => {
                watches.remove(&window_id);
                if let Some(core) = core.as_mut() {
                    core.unwatch(&window_id);
                }
            }
            Ok(Command::Clear) => {
                watches.clear();
                if let Some(core) = core.as_mut() {
                    core.clear();
                }
            }
            Ok(Command::Changed(bus_name)) => {
                changed.insert(bus_name);
                settle_until.get_or_insert_with(|| Instant::now() + SETTLE);
            }
            Err(RecvTimeoutError::Timeout) => {
                let Some(bridge) = core.as_mut() else {
                    settle_until = None;
                    continue;
                };
                if settle_until.is_some_and(|t| t <= Instant::now()) {
                    settle_until = None;
                    let mut outputs = Vec::new();
                    for name in std::mem::take(&mut changed) {
                        outputs.extend(bridge.refresh(Some(&name)));
                    }
                    push(outputs);
                } else if settle_until.is_none() && last_reread.elapsed() >= REREAD {
                    last_reread = Instant::now();
                    if watches.is_empty() {
                        continue;
                    }
                    let outputs = bridge.refresh(None);
                    // A bus that went is connected to again, and each window
                    // watched again on it.
                    let gone = outputs
                        .iter()
                        .any(|o| matches!(o, Output::Unavailable { message, .. } if message.contains("bus went")));
                    push(outputs);
                    if gone && let Ok(bus) = connect(factory.as_ref(), events) {
                        let mut fresh = BridgeCore::new(bus);
                        let mut outputs = Vec::new();
                        for watch in watches.values() {
                            outputs.extend(fresh.watch(watch.clone()));
                        }
                        push(outputs);
                        core = Some(fresh);
                    }
                }
            }
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn connect(factory: Option<&BusFactory>, events: &Sender<Command>) -> Result<Box<dyn Bus + Send>, String> {
    let Some(factory) = factory else {
        return Err("Lever reads no accessibility bus here.".into());
    };
    factory(events.clone()).map_err(|e| format!("The accessibility bus is not available: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::bridge::tests::FakeBus;

    fn wait_for(handle: &BridgeHandle, want: usize) -> Vec<Output> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while got.len() < want && Instant::now() < deadline {
            got.extend(handle.drain());
            std::thread::sleep(Duration::from_millis(10));
        }
        got
    }

    fn watch(id: &str) -> Watch {
        Watch {
            window_id: id.into(),
            pid: 700,
            title: "Notes".into(),
            geometry: (0, 0, 400, 300),
            surface: (400, 300),
        }
    }

    #[test]
    fn with_no_bus_every_window_is_said_to_have_no_tree() {
        let handle = BridgeHandle::start(None).unwrap();
        handle.send(Command::Watch(watch("0x1")));
        let got = wait_for(&handle, 1);
        assert!(
            matches!(&got[..], [Output::Unavailable { window_id, message }] if window_id == "0x1" && message.contains("no accessibility bus")),
            "{got:?}"
        );
    }

    #[test]
    fn the_thread_gives_a_watched_windows_tree_and_each_settled_change() {
        let factory: BusFactory = Box::new(|_events| {
            let mut bus = FakeBus::default();
            bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
            Ok(Box::new(bus) as Box<dyn Bus + Send>)
        });
        let handle = BridgeHandle::start(Some(factory)).unwrap();
        handle.send(Command::Watch(watch("0x1")));
        let got = wait_for(&handle, 1);
        assert!(
            matches!(&got[..], [Output::Give { window_id, nodes, .. }] if window_id == "0x1" && nodes.len() == 3),
            "{got:?}"
        );
        // A change that changed nothing says nothing.
        handle.send(Command::Changed(":1.5".into()));
        std::thread::sleep(SETTLE * 3);
        assert!(handle.drain().is_empty());
        handle.send(Command::Unwatch("0x1".into()));
        handle.send(Command::Clear);
    }
}
