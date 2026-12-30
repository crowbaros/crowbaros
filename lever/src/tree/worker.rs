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

use super::bridge::{BridgeCore, Bus, Output, Prepared, Watch};
use crate::wayland::TreeBridgeEvent;

/// What the bridge's thread is told.
#[derive(Debug)]
pub enum Command {
    /// Fulcrum wants this window's tree, or told of its new title or size.
    Watch(Watch),
    Prepare {
        serial: u32,
        window_id: String,
        stamp: u32,
        node: u32,
        action: u32,
    },
    Invoke {
        serial: u32,
    },
    /// Fulcrum dropped this window's tree.
    Unwatch(String),
    /// Fulcrum went, and every tree with it.
    Clear,
    /// The app with this bus name changed.
    Changed(String),
    /// Fulcrum refused a change to this window's tree, or did not get all of
    /// one: give it the whole tree again, at once, or at the next read when
    /// what was refused was already a whole tree, so a refusal never loops.
    Resync {
        window_id: String,
        now: bool,
    },
    /// Lever is done with the bridge.
    Stop,
}

impl From<TreeBridgeEvent> for Command {
    fn from(event: TreeBridgeEvent) -> Self {
        match event {
            TreeBridgeEvent::Watch(watch) => Self::Watch(watch),
            TreeBridgeEvent::Unwatch(window_id) => Self::Unwatch(window_id),
            TreeBridgeEvent::Refused { window_id, whole } => Self::Resync { window_id, now: !whole },
            TreeBridgeEvent::Prepare {
                serial,
                window_id,
                stamp,
                node,
                action,
            } => Self::Prepare {
                serial,
                window_id,
                stamp,
                node,
                action,
            },
            TreeBridgeEvent::Invoke { serial } => Self::Invoke { serial },
        }
    }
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

    pub(crate) fn fd(&self) -> RawFd {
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
        let mut queue = self.out.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.drain(..).collect()
    }
}

impl Drop for BridgeHandle {
    fn drop(&mut self) {
        // Do not join on drop because a slow app may hold a D-Bus read briefly.
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Command::Stop);
        }
        drop(self.thread.take());
    }
}

/// The bridge's loop: one command at a time, changes settled before they are
/// read, and every watched window read again now and then, however busy the
/// bus is. A bus that went is connected to again, and each window watched
/// again on it; with nothing watched, the bridge lets the bus go.
fn run(
    factory: Option<BusFactory>,
    rx: &mpsc::Receiver<Command>,
    events: &Sender<Command>,
    push: impl Fn(Vec<Output>),
) {
    let mut core: Option<BridgeCore<Box<dyn Bus + Send>>> = None;
    let mut prepared = BTreeMap::<u32, Prepared>::new();
    let mut watches: BTreeMap<String, Watch> = BTreeMap::new();
    let mut changed: BTreeSet<String> = BTreeSet::new();
    let mut settle_until: Option<Instant> = None;
    let mut next_reread = Instant::now() + REREAD;
    loop {
        let now = Instant::now();
        let wait = prepared
            .values()
            .map(|act| act.until.saturating_duration_since(now))
            .min()
            .or_else(|| next_wait(!watches.is_empty(), settle_until, next_reread, now));
        let received = match wait {
            Some(wait) => rx.recv_timeout(wait),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(Command::Prepare {
                serial,
                window_id,
                stamp,
                node,
                action,
            }) => {
                let act = core
                    .as_mut()
                    .and_then(|bridge| bridge.prepare(&window_id, stamp, node, action));
                if let Some(act) = act {
                    prepared.insert(serial, act);
                    push(vec![Output::Ready { serial }]);
                } else {
                    push(vec![Output::Finished { serial, accepted: 0 }]);
                }
            }
            Ok(Command::Invoke { serial }) => {
                let accepted = prepared
                    .remove(&serial)
                    .zip(core.as_mut())
                    .map_or(0, |(act, bridge)| bridge.invoke(act));
                push(vec![Output::Finished { serial, accepted }]);
                if accepted != 0 {
                    next_reread = Instant::now();
                }
            }
            Ok(Command::Watch(watch)) => {
                prepared.retain(|_, act| act.window_id != watch.window_id);
                if watches.is_empty() {
                    next_reread = Instant::now() + REREAD;
                }
                watches.insert(watch.window_id.clone(), watch.clone());
                if core.as_ref().is_some_and(|c| !c.alive()) {
                    core = None;
                }
                match core.as_mut() {
                    Some(bridge) => push(bridge.watch(watch)),
                    None => match connect(factory.as_ref(), events) {
                        Ok(bus) => {
                            let mut bridge = BridgeCore::new(bus);
                            let mut outputs = Vec::new();
                            for watch in watches.values() {
                                outputs.extend(bridge.watch(watch.clone()));
                            }
                            push(outputs);
                            core = Some(bridge);
                        }
                        Err(message) => push(vec![Output::Unavailable {
                            window_id: watch.window_id,
                            message,
                        }]),
                    },
                }
            }
            Ok(Command::Unwatch(window_id)) => {
                prepared.retain(|_, act| act.window_id != window_id);
                watches.remove(&window_id);
                if let Some(bridge) = core.as_mut() {
                    bridge.unwatch(&window_id);
                }
            }
            Ok(Command::Clear) => {
                prepared.clear();
                watches.clear();
                if let Some(bridge) = core.as_mut() {
                    bridge.clear();
                }
            }
            Ok(Command::Resync { window_id, now }) => {
                prepared.retain(|_, act| act.window_id != window_id);
                if let Some(bridge) = core.as_mut() {
                    if now {
                        push(bridge.resync(&window_id));
                    } else {
                        bridge.forget(&window_id);
                    }
                }
            }
            Ok(Command::Changed(bus_name)) => {
                prepared.retain(|_, act| !act.belongs_to(&bus_name));
                changed.insert(bus_name);
                settle_until.get_or_insert_with(|| Instant::now() + SETTLE);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
        prepared.retain(|_, act| Instant::now() < act.until);
        if !prepared.is_empty() {
            continue;
        }
        // Drop the bus connection when idle so registry event subscriptions tear down.
        if watches.is_empty() {
            core = None;
            changed.clear();
            settle_until = None;
            continue;
        }
        let now = Instant::now();
        if settle_until.is_some_and(|t| t <= now) {
            settle_until = None;
            if let Some(bridge) = core.as_mut() {
                let mut outputs = Vec::new();
                for name in std::mem::take(&mut changed) {
                    outputs.extend(bridge.refresh(Some(&name)));
                }
                push(outputs);
            }
        }
        if next_reread <= now {
            next_reread = now + REREAD;
            if core.as_ref().is_some_and(|c| !c.alive()) {
                core = None;
            }
            match core.as_mut() {
                Some(bridge) => push(bridge.refresh(None)),
                None => {
                    if let Ok(bus) = connect(factory.as_ref(), events) {
                        let mut bridge = BridgeCore::new(bus);
                        let mut outputs = Vec::new();
                        for watch in watches.values() {
                            outputs.extend(bridge.watch(watch.clone()));
                        }
                        push(outputs);
                        core = Some(bridge);
                    }
                }
            }
        }
    }
}

/// How long the loop may wait for a command: until changes have settled or
/// the next reread is due, or, with nothing watched, for as long as it takes.
fn next_wait(watching: bool, settle_until: Option<Instant>, next_reread: Instant, now: Instant) -> Option<Duration> {
    watching.then(|| {
        settle_until
            .unwrap_or(next_reread)
            .min(next_reread)
            .saturating_duration_since(now)
    })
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
            alike: 1,
            geometry: (0, 0, 400, 300),
            surface: (400, 300),
            scale_120: crate::tree::bridge::SCALE_ONE,
        }
    }

    /// A fake bus that says it went once `gone` is set.
    struct Fading {
        bus: FakeBus,
        gone: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Bus for Fading {
        fn apps(&mut self) -> Result<Vec<(crate::tree::bridge::NodeKey, u32)>, String> {
            self.bus.apps()
        }

        fn node(&mut self, key: &crate::tree::bridge::NodeKey) -> Result<crate::tree::bridge::RawNode, String> {
            self.bus.node(key)
        }

        fn alive(&self) -> bool {
            !self.gone.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[test]
    fn a_bus_that_went_is_connected_to_again_on_the_next_watch() {
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (g, c) = (Arc::clone(&gone), Arc::clone(&connects));
        let factory: BusFactory = Box::new(move |_events| {
            let first = c.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
            let mut bus = FakeBus::default();
            bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
            Ok(Box::new(Fading {
                bus,
                gone: if first { Arc::clone(&g) } else { Arc::default() },
            }) as Box<dyn Bus + Send>)
        });
        let handle = BridgeHandle::start(Some(factory)).unwrap();
        handle.send(Command::Watch(watch("0x1")));
        assert_eq!(wait_for(&handle, 1).len(), 1);
        gone.store(true, std::sync::atomic::Ordering::Relaxed);
        handle.send(Command::Watch(watch("0x2")));
        let got = wait_for(&handle, 2);
        assert_eq!(connects.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(
            got.iter().all(|o| matches!(o, Output::Give { replace: true, .. })),
            "{got:?}"
        );
    }

    #[test]
    fn a_steady_stream_of_changes_still_gets_each_change_read() {
        let bus = Arc::new(std::sync::Mutex::new({
            let mut bus = FakeBus::default();
            bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
            bus
        }));
        struct Shared(Arc<std::sync::Mutex<FakeBus>>);
        impl Bus for Shared {
            fn apps(&mut self) -> Result<Vec<(crate::tree::bridge::NodeKey, u32)>, String> {
                self.0.lock().unwrap().apps()
            }
            fn node(&mut self, key: &crate::tree::bridge::NodeKey) -> Result<crate::tree::bridge::RawNode, String> {
                self.0.lock().unwrap().node(key)
            }
        }
        let shared = Arc::clone(&bus);
        let factory: BusFactory = Box::new(move |_| Ok(Box::new(Shared(Arc::clone(&shared))) as Box<dyn Bus + Send>));
        let handle = BridgeHandle::start(Some(factory)).unwrap();
        handle.send(Command::Watch(watch("0x1")));
        wait_for(&handle, 1);
        bus.lock()
            .unwrap()
            .nodes
            .get_mut(&crate::tree::bridge::tests::key(":1.5", "/w1/button"))
            .unwrap()
            .name = "Saved".into();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got = Vec::new();
        while got.is_empty() && Instant::now() < deadline {
            handle.send(Command::Changed(":1.5".into()));
            std::thread::sleep(Duration::from_millis(20));
            got.extend(handle.drain());
        }
        assert!(
            matches!(&got[..], [Output::Give { nodes, .. }] if nodes.len() == 1 && nodes[0].name == "Saved"),
            "{got:?}"
        );
    }

    #[test]
    fn with_nothing_watched_the_loop_waits_for_a_command_and_never_spins() {
        let now = Instant::now();
        let past = now.checked_sub(Duration::from_secs(60)).unwrap();
        assert_eq!(next_wait(false, None, past, now), None);
        assert_eq!(next_wait(false, Some(past), past, now), None);
        assert_eq!(next_wait(true, None, now + REREAD, now), Some(REREAD));
        assert_eq!(next_wait(true, Some(now + SETTLE), now + REREAD, now), Some(SETTLE));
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
    fn only_a_live_preparation_can_be_invoked_and_only_once() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&calls);
        let factory: BusFactory = Box::new(move |_events| {
            let mut bus = FakeBus {
                calls: Arc::clone(&log),
                ..FakeBus::default()
            };
            bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
            Ok(Box::new(bus) as Box<dyn Bus + Send>)
        });
        let handle = BridgeHandle::start(Some(factory)).unwrap();
        handle.send(Command::Watch(watch("0x1")));
        let outputs = wait_for(&handle, 1);
        let [Output::Give { stamp, nodes, .. }] = outputs.as_slice() else {
            panic!()
        };
        let node = nodes.iter().find(|n| n.role == "button").unwrap().id;
        let prepare = |serial| {
            handle.send(Command::Prepare {
                serial,
                window_id: "0x1".into(),
                stamp: *stamp,
                node,
                action: 1,
            });
            assert_eq!(wait_for(&handle, 1), [Output::Ready { serial }]);
        };
        let invoke = |serial, accepted| {
            handle.send(Command::Invoke { serial });
            assert_eq!(wait_for(&handle, 1), [Output::Finished { serial, accepted }]);
        };
        invoke(3, 0);
        prepare(4);
        assert!(calls.lock().unwrap().is_empty());
        invoke(4, 1);
        invoke(4, 0);
        prepare(5);
        handle.send(Command::Changed(":1.5".into()));
        invoke(5, 0);
        prepare(6);
        handle.send(Command::Unwatch("0x1".into()));
        invoke(6, 0);
        assert_eq!(calls.lock().unwrap().len(), 1);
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
        handle.send(Command::Changed(":1.5".into()));
        std::thread::sleep(SETTLE * 3);
        assert!(handle.drain().is_empty());
        handle.send(Command::Unwatch("0x1".into()));
        handle.send(Command::Clear);
    }
}
