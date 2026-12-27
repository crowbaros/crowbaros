// SPDX-License-Identifier: MIT

use super::{
    Machine, Scopes,
    auth::{DeviceList, PairingGrant},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const VERSION: u32 = 1;
pub const MAX_FRAME: usize = 1 << 20;
pub const HTTPS_PORT: u16 = 8443;
pub const MAX_NAME_BYTES: usize = 128;

pub fn socket_for_caller(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/crowbar-remote/control"))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Enable { port: Option<u16> },
    Disable,
    Status,
    Pair { scopes: Scopes },
    Devices,
    Revoke { id: String },
    Name { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub enabled: bool,
    pub machine: Machine,
    pub origin: Option<String>,
    pub sessions: usize,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Status(Status),
    Paired(PairingGrant),
    Devices(DeviceList),
    Done,
    Error { message: String },
}
