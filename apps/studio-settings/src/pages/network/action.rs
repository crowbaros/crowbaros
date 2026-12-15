use crate::network::{NetworkBackend, NetworkError, NetworkSnapshot, WifiNetwork, WifiState, WifiStation};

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

pub(super) struct Feedback {
    pub(super) pending_status: String,
    pub(super) done_status: String,
    pub(super) notice: &'static str,
    pub(super) fail_status: &'static str,
    pub(super) ok_event: &'static str,
    pub(super) fail_event: &'static str,
}

impl Action {
    pub(super) fn feedback(&self) -> Feedback {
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
        let changed = || NetworkError::Failed("Wi-Fi changed. Refresh and choose the network again.".into());
        let WifiState::Available(station) = backend.fetch().wifi else {
            return Err(changed());
        };
        if !station.powered || Adapter::from(&station) != *adapter {
            return Err(changed());
        }
        let matches = |selected: &WifiNetwork| station.networks.iter().any(|n| same_target(n, selected));
        match self {
            Self::Scan if !station.scanning => backend.scan(&station.device_path)?,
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
