// SPDX-License-Identifier: MIT
//! The Network page's way to the network actions, and the words it uses for
//! what they answer.

use crate::latest::Begun;
use async_channel::Sender;
use crowbar_actions::dbus_props::watch::ObjectWatcher;
use crowbar_actions::network::{
    self, LinkState, NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkScanArgs, NetworkSnapshot,
    NoPassphrasePrompt, WifiNetwork, WifiSecurity,
};
use crowbar_actions::{ActionError, iwd};
use crowbar_ipc::secret::Secret;
use std::sync::{Mutex, PoisonError};

pub(crate) trait NetworkBackend: Send + Sync {
    fn fetch(&self) -> NetworkSnapshot;
    fn scan(&self, args: &NetworkScanArgs) -> Result<NetworkSnapshot, ActionError>;
    fn connect(&self, args: &NetworkConnectArgs, passphrase: Option<Secret>) -> Result<NetworkSnapshot, ActionError>;
    fn disconnect(&self, args: &NetworkDisconnectArgs) -> Result<NetworkSnapshot, ActionError>;
    fn forget(&self, args: &NetworkForgetArgs, shown: &WifiNetwork) -> Result<NetworkSnapshot, ActionError>;
    /// Sends a reading after each change to Wi-Fi. A change made after this
    /// returns is never missed. Does nothing once it follows them.
    fn follow(&self, changes: &Sender<Begun<NetworkSnapshot>>);
}

#[derive(Debug, Default)]
pub(crate) struct SystemNetworkBackend {
    watcher: Mutex<Option<ObjectWatcher>>,
}

impl NetworkBackend for SystemNetworkBackend {
    fn fetch(&self) -> NetworkSnapshot {
        network::get()
    }

    fn scan(&self, args: &NetworkScanArgs) -> Result<NetworkSnapshot, ActionError> {
        network::scan(args)
    }

    fn connect(&self, args: &NetworkConnectArgs, passphrase: Option<Secret>) -> Result<NetworkSnapshot, ActionError> {
        network::connect(args, passphrase, &NoPassphrasePrompt)
    }

    fn disconnect(&self, args: &NetworkDisconnectArgs) -> Result<NetworkSnapshot, ActionError> {
        network::disconnect(args)
    }

    fn forget(&self, args: &NetworkForgetArgs, shown: &WifiNetwork) -> Result<NetworkSnapshot, ActionError> {
        network::forget(args, Some(shown))
    }

    fn follow(&self, changes: &Sender<Begun<NetworkSnapshot>>) {
        let mut watcher = self.watcher.lock().unwrap_or_else(PoisonError::into_inner);
        if watcher.is_none() {
            let changes = changes.clone();
            *watcher = ObjectWatcher::spawn(iwd::BUS_NAME, move || {
                changes.send_blocking(Begun::read(network::get)).is_ok()
            })
            .ok();
        }
    }
}

pub(crate) fn link_label(state: LinkState) -> &'static str {
    match state {
        LinkState::Up => "Connected",
        LinkState::Down => "Disconnected",
        LinkState::Unknown => "Unknown",
    }
}

pub(crate) fn security_label(security: &WifiSecurity) -> &'static str {
    match security {
        WifiSecurity::Open => "Open",
        WifiSecurity::Psk => "WPA",
        WifiSecurity::Enterprise => "802.1X",
        WifiSecurity::Other(_) => "Secured",
    }
}

pub(crate) fn signal_label(network: &WifiNetwork) -> String {
    match network.signal_dbm {
        Some(dbm) => format!("{dbm} dBm · {}", signal_quality(dbm)),
        None => "Signal unknown".into(),
    }
}

pub(crate) fn signal_quality(dbm: i16) -> &'static str {
    if dbm >= -55 {
        "Excellent"
    } else if dbm >= -67 {
        "Good"
    } else if dbm >= -78 {
        "Fair"
    } else {
        "Weak"
    }
}
