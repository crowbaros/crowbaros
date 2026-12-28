// SPDX-License-Identifier: MIT

use crowbar_actions::remote::{self, RemoteArgs, RemoteEnableArgs, RemoteNameArgs, RemotePairArgs, RemoteRevokeArgs};
use crowbar_protocol::remote::{
    Scopes,
    auth::{DeviceList, PairingGrant},
    control::Status,
};

pub(crate) trait RemoteBackend: Send + Sync {
    fn status(&self) -> Result<Status, String>;
    fn devices(&self) -> Result<DeviceList, String>;
    fn enable(&self, port: u16) -> Result<(), String>;
    fn disable(&self) -> Result<(), String>;
    fn name(&self, name: String) -> Result<(), String>;
    fn pair(&self, scopes: Scopes) -> Result<PairingGrant, String>;
    fn revoke(&self, id: String) -> Result<(), String>;
}

pub(crate) struct SystemRemoteBackend;

impl RemoteBackend for SystemRemoteBackend {
    fn status(&self) -> Result<Status, String> {
        remote::status(&RemoteArgs {}).map_err(|error| error.message)
    }

    fn devices(&self) -> Result<DeviceList, String> {
        remote::devices(&RemoteArgs {}).map_err(|error| error.message)
    }

    fn enable(&self, port: u16) -> Result<(), String> {
        remote::enable(&RemoteEnableArgs { port: Some(port) }).map_err(|error| error.message)
    }

    fn disable(&self) -> Result<(), String> {
        remote::disable(&RemoteArgs {}).map_err(|error| error.message)
    }

    fn name(&self, name: String) -> Result<(), String> {
        remote::name(&RemoteNameArgs { name }).map_err(|error| error.message)
    }

    fn pair(&self, scopes: Scopes) -> Result<PairingGrant, String> {
        remote::pair(&RemotePairArgs { scopes }).map_err(|error| error.message)
    }

    fn revoke(&self, id: String) -> Result<(), String> {
        remote::revoke(&RemoteRevokeArgs { id }).map_err(|error| error.message)
    }
}

pub(super) struct Snapshot {
    pub(super) status: Status,
    pub(super) devices: Result<DeviceList, String>,
}

impl Snapshot {
    pub(super) fn read(backend: &dyn RemoteBackend) -> Result<Self, String> {
        Ok(Self {
            status: backend.status()?,
            devices: backend.devices(),
        })
    }
}

pub(super) enum Change {
    Enable(u16),
    Disable,
    Rename(String),
    Pair(Scopes),
    Revoke(String),
}

impl Change {
    pub(super) fn progress(&self) -> &'static str {
        match self {
            Self::Enable(_) => "Turning on remote access…",
            Self::Disable => "Turning off remote access…",
            Self::Rename(_) => "Saving the machine name…",
            Self::Pair(_) => "Creating a pairing code…",
            Self::Revoke(_) => "Revoking access…",
        }
    }

    pub(super) fn apply(self, backend: &dyn RemoteBackend) -> Result<Option<PairingGrant>, String> {
        match self {
            Self::Enable(port) => backend.enable(port)?,
            Self::Disable => backend.disable()?,
            Self::Rename(name) => backend.name(name)?,
            Self::Pair(scopes) => return backend.pair(scopes).map(Some),
            Self::Revoke(id) => backend.revoke(id)?,
        }
        Ok(None)
    }
}
