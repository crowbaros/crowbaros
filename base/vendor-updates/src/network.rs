// SPDX-License-Identifier: MIT
//! Which way out of this machine the kernel knows, so that a check that
//! failed is made again once the network is back.

use std::collections::BTreeSet;
use std::fs;

const IPV4: &str = "/proc/net/route";
const IPV6: &str = "/proc/net/ipv6_route";
const ANYWHERE: &str = "00000000";
const LOOPBACK: &str = "lo";

pub(crate) type Routes = BTreeSet<(String, String)>;

pub(crate) fn default_routes() -> Routes {
    let read = |path| fs::read_to_string(path).unwrap_or_default();
    routes_in(&read(IPV4), &read(IPV6))
}

fn routes_in(ipv4: &str, ipv6: &str) -> Routes {
    let ipv4 = ipv4.lines().filter_map(|line| {
        let columns: Vec<_> = line.split_whitespace().collect();
        let [interface, to, gateway, _, _, _, _, mask, ..] = columns.as_slice() else {
            return None;
        };
        (*to == ANYWHERE && *mask == ANYWHERE).then_some((*interface, *gateway))
    });
    let ipv6 = ipv6.lines().filter_map(|line| {
        let columns: Vec<_> = line.split_whitespace().collect();
        let [to, length, _, _, gateway, _, _, _, _, interface] = columns.as_slice() else {
            return None;
        };
        let anywhere = *length == "00" && to.bytes().all(|digit| digit == b'0');
        anywhere.then_some((*interface, *gateway))
    });
    ipv4.chain(ipv6)
        .filter(|(interface, _)| *interface != LOOPBACK)
        .map(|(interface, gateway)| (interface.to_string(), gateway.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
    const HERE: &str = "eth0\t0002000A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n";
    const OUT: &str = "eth0\t00000000\t0202000A\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
    const NOWHERE_6: &str = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200       lo\n";
    const OUT_6: &str = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fec00000000000000000000000000002 00000400 00000001 00000000 00450003     eth0\n";
    const HERE_6: &str = "fec00000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00400001     eth0\n";

    #[test]
    fn only_a_way_out_of_the_machine_counts() {
        let offline = routes_in(&format!("{HEADER}{HERE}"), &format!("{HERE_6}{NOWHERE_6}"));
        assert_eq!(offline, Routes::new());
        assert_eq!(routes_in("", ""), offline);
        let online = routes_in(&format!("{HEADER}{OUT}{HERE}"), &format!("{NOWHERE_6}{OUT_6}"));
        assert_eq!(
            online.into_iter().collect::<Vec<_>>(),
            [
                ("eth0".to_string(), "0202000A".to_string()),
                ("eth0".to_string(), "fec00000000000000000000000000002".to_string()),
            ]
        );
    }

    #[test]
    fn a_route_in_use_is_the_same_route() {
        let used = OUT_6.replace("00000001 00000000", "00000009 000004d2");
        assert_ne!(used, OUT_6);
        assert_eq!(routes_in("", &used), routes_in("", OUT_6));
    }
}
