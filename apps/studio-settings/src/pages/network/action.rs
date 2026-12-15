use super::NetworkPage;
use crate::Settings;
use crate::network::{NetworkBackend, NetworkError, NetworkSnapshot, WifiNetwork, WifiState, WifiStation};
use crate::pages::PageId;
use gpui::{Context, Focusable, Window};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Adapter {
    path: String,
    name: String,
}

impl From<&WifiStation> for Adapter {
    fn from(station: &WifiStation) -> Self {
        Self {
            path: station.device_path.clone(),
            name: station.device_name.clone(),
        }
    }
}

pub(super) fn same_network(a: &WifiNetwork, b: &WifiNetwork) -> bool {
    a.path == b.path && a.ssid == b.ssid && a.security == b.security
}

pub(super) fn same_target(a: &WifiNetwork, b: &WifiNetwork) -> bool {
    same_network(a, b)
        && a.connected == b.connected
        && a.known == b.known
        && a.known_network_path == b.known_network_path
}

pub(super) enum Action {
    Scan,
    Connect(WifiNetwork, Option<String>),
    Disconnect(WifiNetwork),
    Forget(WifiNetwork),
}

struct Feedback {
    pending_status: String,
    done_status: String,
    notice: &'static str,
    fail_status: &'static str,
    ok_event: &'static str,
    fail_event: &'static str,
}

impl Action {
    fn feedback(&self) -> Feedback {
        match self {
            Self::Scan => Feedback {
                pending_status: "Scanning for Wi-Fi networks…".into(),
                done_status: "Wi-Fi scan updated.".into(),
                fail_status: "Wi-Fi scan failed.",
                notice: "Scan updated",
                ok_event: "wifi-scanned",
                fail_event: "wifi-scan-failed",
            },
            Self::Connect(WifiNetwork { ssid, .. }, _) => Feedback {
                pending_status: format!("Connecting to {ssid}…"),
                done_status: format!("Connected to {ssid}."),
                fail_status: "Wi-Fi connection failed.",
                notice: "Connected",
                ok_event: "wifi-connected",
                fail_event: "wifi-connect-failed",
            },
            Self::Disconnect(_) => Feedback {
                pending_status: "Disconnecting Wi-Fi…".into(),
                done_status: "Wi-Fi disconnected.".into(),
                fail_status: "Could not disconnect Wi-Fi.",
                notice: "Disconnected",
                ok_event: "wifi-disconnected",
                fail_event: "wifi-disconnect-failed",
            },
            Self::Forget(WifiNetwork { ssid, .. }) => Feedback {
                pending_status: format!("Forgetting {ssid}…"),
                done_status: format!("Forgot {ssid}."),
                fail_status: "Could not forget network.",
                notice: "Network forgotten",
                ok_event: "wifi-forgotten",
                fail_event: "wifi-forget-failed",
            },
        }
    }

    pub(super) fn run(self, backend: &dyn NetworkBackend, adapter: &Adapter) -> Result<NetworkSnapshot, NetworkError> {
        let changed = || NetworkError::Failed("Wi-Fi changed. Choose Refresh and try again.".into());
        let snapshot = backend.fetch();
        let WifiState::Available(station) = &snapshot.wifi else {
            return Err(changed());
        };
        if !station.powered || Adapter::from(station) != *adapter {
            return Err(changed());
        }
        let matches = |selected: &WifiNetwork| station.networks.iter().any(|n| same_target(n, selected));
        match self {
            Self::Scan if station.scanning => return Ok(snapshot),
            Self::Scan => backend.scan(&station.device_path)?,
            Self::Connect(network, passphrase) if matches(&network) && !network.connected => {
                backend.connect(&network.path, passphrase)?;
            }
            Self::Disconnect(network)
                if matches(&network) && network.connected && station.connected_ssid.as_ref() == Some(&network.ssid) =>
            {
                backend.disconnect(&station.device_path)?;
            }
            Self::Forget(network) if matches(&network) && network.known => {
                backend.forget(network.known_network_path.as_deref().ok_or_else(changed)?)?;
            }
            _ => return Err(changed()),
        }
        Ok(backend.fetch())
    }
}

impl NetworkPage {
    pub(super) fn clear_prompt(&mut self, window: Option<&mut Window>, cx: &mut Context<Settings>) -> bool {
        let had_prompt = self.state.clear_prompt();
        self.passphrase_input.update(cx, |input, cx| {
            input.clear(cx);
            input.set_masked(true, cx);
        });
        if had_prompt && let Some(window) = window {
            window.focus(&self.scan_focus, cx);
        }
        had_prompt
    }

    pub(super) fn open_prompt(&mut self, network: WifiNetwork, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.open_prompt(network) {
            return;
        }
        self.passphrase_input.update(cx, |input, cx| {
            input.clear(cx);
            input.set_masked(true, cx);
        });
        let handle = self.passphrase_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(super) fn submit_passphrase(&mut self, window: Option<&mut Window>, cx: &mut Context<Settings>) -> bool {
        let input = self.passphrase_input.read(cx);
        if !self.state.can_submit_passphrase(input.is_empty(), input.is_composing()) {
            return false;
        }
        let Some(prompt) = self.state.wifi_prompt.clone() else {
            return false;
        };
        let secret = self.passphrase_input.update(cx, crowbar_ui::TextInput::take_text);
        self.clear_prompt(window, cx);
        self.mutate_network(Action::Connect(prompt, Some(secret)), cx);
        true
    }

    pub(super) fn mutate_network(&mut self, action: Action, cx: &mut Context<Settings>) {
        let Some(adapter) = self.adapter.clone() else { return };
        let scan = matches!(action, Action::Scan);
        let mut meta = action.feedback();
        if !self.state.begin_mutation(meta.pending_status) {
            return;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { action.run(backend.as_ref(), &adapter) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if scan
                && let Ok(snapshot) = &result
                && matches!(&snapshot.wifi, WifiState::Available(st) if st.scanning)
            {
                meta.notice = "Scanning…";
                meta.done_status = "Scanning for Wi-Fi networks…".into();
            }
            let _ = this.update(cx, |this, cx| {
                match this
                    .pages
                    .network
                    .state
                    .finish_mutation(result, meta.done_status, meta.notice, meta.fail_status)
                {
                    Ok(()) => {
                        if this.page == PageId::Network && !this.navigation.browsing {
                            this.navigation.reveal = true;
                        }
                        log::info!("STUDIO event={}", meta.ok_event);
                    }
                    Err(msg) => log::warn!("STUDIO event={} {msg}", meta.fail_event),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
