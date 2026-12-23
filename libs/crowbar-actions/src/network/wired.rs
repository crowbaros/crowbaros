// SPDX-License-Identifier: MIT
//! The machine's interfaces, as `ip` lists them.

use super::{EthernetInterface, LinkState};
use crate::apps::{LaunchEnd, wait_for_launch};
use rustix::fs::MemfdFlags;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const PROGRAM: &str = "ip";
const SYS_NET: &str = "/sys/class/net";
const LIMIT: Duration = Duration::from_secs(3);

#[derive(Debug, Deserialize)]
struct IpLink {
    ifname: String,
    #[serde(default)]
    operstate: String,
    #[serde(default)]
    link_type: String,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    flags: Vec<String>,
    #[serde(default)]
    addr_info: Vec<IpAddress>,
}

#[derive(Debug, Deserialize)]
struct IpAddress {
    family: String,
    local: String,
    prefixlen: u8,
    #[serde(default)]
    scope: String,
}

/// The wired interfaces, and the addresses of every interface by its name.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Interfaces {
    pub(super) wired: Vec<EthernetInterface>,
    pub(super) addresses: HashMap<String, Vec<String>>,
}

pub(super) fn parse(raw: &str, wireless: &HashSet<String>) -> Interfaces {
    let mut links: Vec<IpLink> = serde_json::from_str(raw).unwrap_or_default();
    links.retain(|link| link.link_type == "ether" && link.ifname != "lo");
    links.sort_by(|a, b| a.ifname.cmp(&b.ifname));
    let mut found = Interfaces::default();
    for link in links {
        let flag = |name: &str| link.flags.iter().any(|flag| flag == name);
        let state = match link.operstate.to_ascii_uppercase().as_str() {
            "UP" => LinkState::Up,
            "DOWN" | "LOWERLAYERDOWN" | "NOTPRESENT" => LinkState::Down,
            _ if flag("LOWER_UP") && !flag("NO-CARRIER") => LinkState::Up,
            _ => LinkState::Unknown,
        };
        let addresses: Vec<String> = link
            .addr_info
            .iter()
            .filter(|addr| !matches!(addr.scope.as_str(), "link" | "host"))
            .filter(|addr| matches!(addr.family.as_str(), "inet" | "inet6"))
            .map(|addr| format!("{}/{}", addr.local, addr.prefixlen))
            .collect();
        found.addresses.insert(link.ifname.clone(), addresses.clone());
        if !wireless.contains(&link.ifname) {
            found.wired.push(EthernetInterface {
                name: link.ifname,
                state,
                addresses,
                mac: link.address,
            });
        }
    }
    found
}

fn wireless_interfaces() -> HashSet<String> {
    let Ok(entries) = std::fs::read_dir(SYS_NET) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| Path::new(SYS_NET).join(name).join("wireless").is_dir())
        .collect()
}

/// What `command` printed, once it has ended well. One still running after
/// `limit` is killed and gives nothing.
fn printed(mut command: Command, limit: Duration) -> Option<String> {
    let mut printed = File::from(rustix::fs::memfd_create(PROGRAM, MemfdFlags::CLOEXEC).ok()?);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(printed.try_clone().ok()?)
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    match wait_for_launch(&mut child, limit) {
        Ok(LaunchEnd::Exited(status)) if status.success() => {}
        _ => return None,
    }
    let mut text = Vec::new();
    printed.rewind().ok()?;
    printed.read_to_end(&mut text).ok()?;
    Some(String::from_utf8_lossy(&text).into_owned())
}

pub(super) fn read_from(command: Command, limit: Duration, wireless: &HashSet<String>) -> Interfaces {
    printed(command, limit).map_or_else(Interfaces::default, |raw| parse(&raw, wireless))
}

pub(super) fn read(mut wireless: HashSet<String>) -> Interfaces {
    wireless.extend(wireless_interfaces());
    let mut command = Command::new(PROGRAM);
    command.args(["-j", "addr", "show"]);
    read_from(command, LIMIT, &wireless)
}
