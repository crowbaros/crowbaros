use super::BluetoothPage;
use crate::Settings;
use crate::bluetooth::{BluetoothBackend, Reading, Scan, reading};
use crate::latest::Begun;
use crate::pages::PageId;
use crowbar_actions::ActionError;
use crowbar_actions::bluetooth::{
    BluetoothAdapter, BluetoothDevice, BluetoothDeviceArgs, BluetoothSetArgs, BluetoothSnapshot,
};
use gpui::{Context, Task};
use std::sync::Arc;
use std::time::Duration;

/// How long the page scans before it stops by itself.
pub(crate) const SCAN_LIMIT: Duration = Duration::from_secs(60);

pub(super) fn same_actions(a: &BluetoothDevice, b: &BluetoothDevice) -> bool {
    a.paired == b.paired && a.connected == b.connected
}

#[derive(Clone)]
pub(super) enum Action {
    Power(bool),
    Discovery(bool),
    Pair(BluetoothDevice),
    Connect(BluetoothDevice),
    Disconnect(BluetoothDevice),
    Forget(BluetoothDevice),
}

struct Feedback {
    op: &'static str,
    pending: String,
    done: String,
}

/// A scan of the page's own with the timer that ends it.
pub(super) struct Held {
    scan: Box<dyn Scan>,
    _limit: Task<()>,
}

type Outcome = Result<(Option<Box<dyn Scan>>, BluetoothSnapshot), ActionError>;

impl Action {
    fn feedback(&self) -> Feedback {
        match self {
            Self::Power(true) => Feedback {
                op: "power-on",
                pending: "Turning Bluetooth on…".into(),
                done: String::new(),
            },
            Self::Power(false) => Feedback {
                op: "power-off",
                pending: "Turning Bluetooth off…".into(),
                done: String::new(),
            },
            Self::Discovery(true) => Feedback {
                op: "start-discovery",
                pending: "Scanning for Bluetooth devices…".into(),
                done: String::new(),
            },
            Self::Discovery(false) => Feedback {
                op: "stop-discovery",
                pending: "Stopping Bluetooth scan…".into(),
                done: String::new(),
            },
            Self::Pair(device) => Feedback {
                op: "pair",
                pending: format!("Pairing with {}…", device.name),
                done: format!("Paired with {}.", device.name),
            },
            Self::Connect(device) => Feedback {
                op: "connect",
                pending: format!("Connecting to {}…", device.name),
                done: format!("Connected to {}.", device.name),
            },
            Self::Disconnect(device) => Feedback {
                op: "disconnect",
                pending: format!("Disconnecting {}…", device.name),
                done: format!("Disconnected {}.", device.name),
            },
            Self::Forget(device) => Feedback {
                op: "forget",
                pending: format!("Forgetting {}…", device.name),
                done: format!("Forgot {}.", device.name),
            },
        }
    }

    fn run(&self, backend: &dyn BluetoothBackend, adapter: &BluetoothAdapter, own: Option<Box<dyn Scan>>) -> Outcome {
        let target = |device: &BluetoothDevice| BluetoothDeviceArgs {
            address: device.address.clone(),
            name: Some(device.name.clone()),
        };
        let snapshot = match self {
            Self::Power(powered) => backend.set(&BluetoothSetArgs {
                powered: *powered,
                adapter: Some(adapter.address.clone()).filter(|address| !address.is_empty()),
            }),
            Self::Discovery(true) => {
                drop(own);
                return backend.start_scan().map(|(scan, snapshot)| (Some(scan), snapshot));
            }
            Self::Discovery(false) => match own {
                Some(own) => own.stop(),
                None => backend.fetch().and_then(|snapshot| {
                    if scanning(&snapshot) {
                        Err(ActionError::unavailable(
                            "Another program is scanning. Only that program can stop its scan.",
                        ))
                    } else {
                        Ok(snapshot)
                    }
                }),
            },
            Self::Pair(device) => backend.pair(&target(device)),
            Self::Connect(device) => backend.connect(&target(device)),
            Self::Disconnect(device) => backend.disconnect(&target(device)),
            Self::Forget(device) => backend.remove(&target(device)),
        };
        snapshot.map(|snapshot| (None, snapshot))
    }
}

fn scanning(snapshot: &BluetoothSnapshot) -> bool {
    snapshot.adapter.as_ref().is_some_and(|adapter| adapter.scanning)
}

fn drop_elsewhere(value: impl Send + 'static, cx: &Context<Settings>) {
    cx.background_executor().spawn(async move { drop(value) }).detach();
}

impl Settings {
    /// Shows a reading that the page did not ask for.
    pub(crate) fn sync_bluetooth(&mut self, reading: Begun<Reading>, cx: &mut Context<Self>) {
        let page = &mut self.pages.bluetooth;
        let before = page.state.addresses();
        let shown = page.state.apply_synced(reading);
        if self.page == PageId::Bluetooth && page.state.take_overtaken() {
            page.read_again(cx);
        }
        if !shown {
            return;
        }
        let after = page.state.addresses();
        page.drop_scan_without_power(cx);
        if self.page == PageId::Bluetooth && !after.starts_with(&before) && !self.navigation.browsing {
            self.navigation.reveal = true;
        }
        log::info!("STUDIO event=bluetooth-synced devices={}", after.len());
        cx.notify();
    }
}

impl BluetoothPage {
    pub(super) fn mutate_bluetooth(&mut self, action: Action, cx: &mut Context<Settings>) {
        let Some(adapter) = self.adapter.clone() else { return };
        if self.scan_stopping && matches!(action, Action::Discovery(false)) {
            return;
        }
        let Feedback { op, pending, done } = action.feedback();
        if !self.state.begin_mutation(pending) {
            return;
        }
        let own = matches!(action, Action::Discovery(_))
            .then(|| self.scan.take().map(|held| held.scan))
            .flatten();
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let outcome = action.run(backend.as_ref(), &adapter, own);
            let others = matches!((&action, &outcome), (Action::Discovery(false), Ok((_, now))) if scanning(now));
            (outcome, others)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, others) = task.await;
            let _ = this.update(cx, |this, cx| {
                let on_page = this.page == PageId::Bluetooth;
                let page = &mut this.pages.bluetooth;
                let result = outcome.map(|(scan, snapshot)| {
                    match scan {
                        Some(scan) if on_page => page.hold(scan, cx),
                        Some(scan) => drop_elsewhere(scan, cx),
                        None => {}
                    }
                    snapshot
                });
                let done = if others {
                    "Another program is still scanning.".into()
                } else {
                    done
                };
                let result = page.state.finish_mutation(result, done);
                page.drop_scan_without_power(cx);
                let read_again = page.state.take_overtaken() || result.is_err();
                match result {
                    Ok(()) => {
                        if on_page && !this.navigation.browsing {
                            this.navigation.reveal = true;
                        }
                        log::info!("STUDIO event=bluetooth-updated op={op}");
                    }
                    Err(msg) => log::warn!("STUDIO event=bluetooth-update-failed op={op} {msg}"),
                }
                if read_again && on_page {
                    this.pages.bluetooth.read_again(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn hold(&mut self, scan: Box<dyn Scan>, cx: &mut Context<Settings>) {
        let limit = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCAN_LIMIT).await;
            let _ = this.update(cx, |this, cx| this.pages.bluetooth.end_scan_at_limit(cx));
        });
        self.scan = Some(Held { scan, _limit: limit });
    }

    fn end_scan_at_limit(&mut self, cx: &mut Context<Settings>) {
        let Some(Held { scan, .. }) = self.scan.take() else {
            return;
        };
        log::info!("STUDIO event=bluetooth-scan-ended");
        self.scan_stopping = true;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { Begun::read(|| reading(scan.stop())) });
        cx.spawn(async move |this, cx| {
            let stopped = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pages.bluetooth.scan_stopping = false;
                cx.notify();
                this.sync_bluetooth(stopped, cx);
            });
        })
        .detach();
    }

    pub(super) fn drop_scan_without_power(&mut self, cx: &Context<Settings>) {
        let powered = matches!(
            self.state.async_state.value(),
            Some(Ok(snapshot)) if snapshot.adapter.as_ref().is_some_and(|adapter| adapter.powered)
        );
        if !powered {
            self.drop_scan(cx);
        }
    }

    pub(super) fn drop_scan(&mut self, cx: &Context<Settings>) {
        if let Some(Held { scan, .. }) = self.scan.take() {
            drop_elsewhere(scan, cx);
        }
    }

    /// Reads on another thread and gives `done` the answer. The page starts
    /// to follow BlueZ first when it does not yet, so no change falls between
    /// the two.
    pub(super) fn read(
        &self,
        cx: &mut Context<Settings>,
        done: impl FnOnce(&mut Settings, Begun<Reading>, &mut Context<Settings>) + 'static,
    ) {
        let readings = self.watch.is_none().then(|| listen(cx));
        let backend = Arc::clone(&self.backend);
        let task = cx.background_executor().spawn(async move {
            let watch = readings.and_then(|readings| backend.watch(readings));
            (watch, Begun::read(|| reading(backend.fetch())))
        });
        cx.spawn(async move |this, cx| {
            let (watch, reading) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.bluetooth;
                if this.page == PageId::Bluetooth && page.watch.is_none() {
                    page.watch = watch;
                } else {
                    drop_elsewhere(watch, cx);
                }
                done(this, reading, cx);
            });
        })
        .detach();
    }

    pub(super) fn read_again(&self, cx: &mut Context<Settings>) {
        self.read(cx, Settings::sync_bluetooth);
    }

    pub(super) fn stop_following(&mut self, cx: &Context<Settings>) {
        drop_elsewhere(self.watch.take(), cx);
    }
}

fn listen(cx: &Context<Settings>) -> async_channel::Sender<Begun<Reading>> {
    let (tx, rx) = async_channel::unbounded();
    cx.spawn(async move |this, cx| {
        while let Ok(reading) = rx.recv().await {
            if this.update(cx, |this, cx| this.sync_bluetooth(reading, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    tx
}
