use super::NetworkPage;
use crate::Settings;
use crate::network::NetworkBackend;
use crate::pages::PageId;
use crowbar_actions::ErrorKind;
use crowbar_actions::network::{
    HOW_TO_CHECK, HOW_TO_TURN_ON, NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkScanArgs,
    NetworkSnapshot, WifiNetwork, WifiState,
};
use crowbar_ipc::secret::{Secret, wipe};
use gpui::{Context, Focusable, Window};
use std::sync::Arc;

const CHANGED: &str = "Wi-Fi changed. Choose Refresh and try again.";

pub(super) fn same_target(a: &WifiNetwork, b: &WifiNetwork) -> bool {
    a.name() == b.name() && a.in_use() == b.in_use() && a.known == b.known
}

pub(super) fn typed_secret(text: String) -> Secret {
    let mut bytes = text.into_bytes();
    let mut secret = Secret::with_capacity(bytes.len());
    secret.extend_from_slice(&bytes);
    wipe_with_room(&mut bytes);
    secret
}

/// Zeroes the bytes and the room after them, where longer text may have been.
pub(super) fn wipe_with_room(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.capacity(), 0);
    wipe(bytes);
}

pub(super) enum Action {
    Scan,
    Connect(WifiNetwork, Option<Secret>),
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

    pub(super) fn run(self, backend: &dyn NetworkBackend, adapter: String) -> Result<NetworkSnapshot, String> {
        let adapter = Some(adapter);
        let expects_no_passphrase = matches!(&self, Self::Connect(_, None));
        match self {
            Self::Scan => backend.scan(&NetworkScanArgs { adapter }),
            Self::Connect(network, passphrase) => backend.connect(
                &NetworkConnectArgs {
                    ssid: network.ssid,
                    security: Some(network.security),
                    adapter,
                    passphrase_file: None,
                },
                passphrase,
            ),
            Self::Disconnect(network) => backend.disconnect(&NetworkDisconnectArgs {
                ssid: Some(network.ssid),
                security: Some(network.security),
                adapter,
            }),
            Self::Forget(network) => backend.forget(
                &NetworkForgetArgs {
                    ssid: network.ssid.clone(),
                    security: Some(network.security.clone()),
                    adapter,
                },
                &network,
            ),
        }
        .map_err(|err| match err.kind {
            ErrorKind::Conflict => CHANGED.into(),
            ErrorKind::InvalidInput if expects_no_passphrase => CHANGED.into(),
            _ => err
                .message
                .replace(HOW_TO_TURN_ON, "Turn it on and try again.")
                .replace(HOW_TO_CHECK, "Choose Refresh to check."),
        })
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
        let secret = typed_secret(self.passphrase_input.update(cx, crowbar_ui::TextInput::take_text));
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
            .spawn(async move { action.run(backend.as_ref(), adapter) });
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
                    Err(_) => log::warn!("STUDIO event={}", meta.fail_event),
                }
                this.pages.network.read_if_overtaken(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
