// SPDX-License-Identifier: MIT
//! The machine's interfaces, as `ip` lists them.

use super::{EthernetInterface, LinkState};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

const PROGRAM: &str = "ip";
const SYS_NET: &str = "/sys/class/net";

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
pub(super) fn read(mut wireless: HashSet<String>) -> Interfaces {
    wireless.extend(wireless_interfaces());
    match Command::new(PROGRAM).args(["-j", "addr", "show"]).output() {
        Ok(output) if output.status.success() => parse(&String::from_utf8_lossy(&output.stdout), &wireless),
        _ => Interfaces::default(),
    }
}
