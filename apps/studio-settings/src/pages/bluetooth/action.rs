use super::BluetoothPage;
use crate::Settings;
use crate::bluetooth::{BluetoothAdapter, BluetoothBackend, BluetoothDevice, BluetoothError, BluetoothState};
use crate::pages::PageId;
use gpui::Context;
use std::sync::Arc;

pub(super) fn same_adapter(a: &BluetoothAdapter, b: &BluetoothAdapter) -> bool {
    a.path == b.path && a.address == b.address
}

pub(super) fn same_device(a: &BluetoothDevice, b: &BluetoothDevice) -> bool {
    a.path == b.path && a.adapter_path == b.adapter_path && a.address == b.address && a.name == b.name
}

pub(super) fn same_target(a: &BluetoothDevice, b: &BluetoothDevice) -> bool {
    same_device(a, b) && a.paired == b.paired && a.connected == b.connected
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
    notice: &'static str,
}

impl Action {
    fn feedback(&self) -> Feedback {
        match self {
            Self::Power(true) => Feedback {
                op: "power-on",
                pending: "Turning Bluetooth on…".into(),
                done: "Bluetooth turned on.".into(),
                notice: "Bluetooth on",
            },
            Self::Power(false) => Feedback {
                op: "power-off",
                pending: "Turning Bluetooth off…".into(),
                done: "Bluetooth turned off.".into(),
                notice: "Bluetooth off",
            },
            Self::Discovery(true) => Feedback {
                op: "start-discovery",
                pending: "Scanning for Bluetooth devices…".into(),
                done: "Scanning for nearby devices.".into(),
                notice: "Scanning…",
            },
            Self::Discovery(false) => Feedback {
                op: "stop-discovery",
                pending: "Stopping Bluetooth scan…".into(),
                done: "Bluetooth scan stopped.".into(),
                notice: "Scan stopped",
            },
            Self::Pair(device) => Feedback {
                op: "pair",
                pending: format!("Pairing with {}…", device.name),
                done: format!("Paired with {}.", device.name),
                notice: "Paired",
            },
            Self::Connect(device) => Feedback {
                op: "connect",
                pending: format!("Connecting to {}…", device.name),
                done: format!("Connected to {}.", device.name),
                notice: "Connected",
            },
            Self::Disconnect(device) => Feedback {
                op: "disconnect",
                pending: format!("Disconnecting {}…", device.name),
                done: format!("Disconnected {}.", device.name),
                notice: "Disconnected",
            },
            Self::Forget(device) => Feedback {
                op: "forget",
                pending: format!("Forgetting {}…", device.name),
                done: format!("Forgot {}.", device.name),
                notice: "Device forgotten",
            },
        }
    }

    pub(super) fn run(
        &self,
        backend: &dyn BluetoothBackend,
        selected: &BluetoothAdapter,
    ) -> Result<BluetoothState, BluetoothError> {
        let changed = || BluetoothError::Failed("Bluetooth changed. Choose Refresh and try again.".into());
        let BluetoothState::Available { adapter, devices } = backend.fetch() else {
            return Err(changed());
        };
        if !same_adapter(&adapter, selected) || adapter.powered != selected.powered {
            return Err(changed());
        }
        let matches = |target: &BluetoothDevice| {
            adapter.powered && target.adapter_path == adapter.path && devices.iter().any(|d| same_target(target, d))
        };
        match self {
            Self::Power(on) if *on != adapter.powered => backend.set_powered(&adapter.path, *on)?,
            Self::Discovery(scan) if adapter.powered && *scan != adapter.discovering => {
                backend.set_discovery(&adapter.path, *scan)?;
            }
            Self::Pair(d) if matches(d) && !d.paired && !d.connected => backend.pair(&d.path)?,
            Self::Connect(d) if matches(d) && d.paired && !d.connected => backend.connect(&d.path)?,
            Self::Disconnect(d) if matches(d) && d.connected => backend.disconnect(&d.path)?,
            Self::Forget(d) if matches(d) && d.paired => backend.forget(&adapter.path, &d.path)?,
            _ => return Err(changed()),
        }
        Ok(backend.fetch())
    }
}

impl BluetoothPage {
    pub(super) fn mutate_bluetooth(&mut self, action: Action, cx: &mut Context<Settings>) {
        let Some(adapter) = self.adapter.clone() else { return };
        let Feedback {
            op,
            pending,
            done,
            notice,
        } = action.feedback();
        if !self.state.begin_mutation(pending) {
            return;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { action.run(backend.as_ref(), &adapter) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.bluetooth.state.finish_mutation(result, done, notice) {
                    Ok(()) => {
                        if this.page == PageId::Bluetooth && !this.navigation.browsing {
                            this.navigation.reveal = true;
                        }
                        log::info!("STUDIO event=bluetooth-updated op={op}");
                    }
                    Err(msg) => log::warn!("STUDIO event=bluetooth-update-failed op={op} {msg}"),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
