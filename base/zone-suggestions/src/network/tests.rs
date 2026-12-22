// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;

const GATEWAY: [u8; 4] = [192, 0, 2, 254];
const ROUTER: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ETHERNET: u16 = LINK_ETHERNET;
const NO_ADDRESS: u16 = 0xfffe;

fn route(kind: u8, link: i32, gateway: Option<&[u8]>) -> Vec<u8> {
    let mut body = vec![0; ROUTE_HEADER];
    body[7] = kind;
    put(&mut body, ROUTE_LINK, &link.to_ne_bytes());
    if let Some(gateway) = gateway {
        put(&mut body, ROUTE_GATEWAY, gateway);
    }
    body
}

fn link(hardware: u16, kind: Option<&[u8]>) -> Vec<u8> {
    let mut body = vec![0; LINK_HEADER];
    body[2..4].copy_from_slice(&hardware.to_ne_bytes());
    put(&mut body, 3, b"wlan0\0");
    if let Some(kind) = kind {
        let mut info = Vec::new();
        put(&mut info, LINK_INFO_KIND, kind);
        put(&mut body, LINK_INFO | 0x8000, &info);
    }
    body
}

fn neighbour(address: Option<&[u8]>) -> Vec<u8> {
    let mut body = vec![0; NEIGHBOUR_HEADER];
    put(&mut body, NEIGHBOUR_ADDRESS, &GATEWAY);
    if let Some(address) = address {
        put(&mut body, NEIGHBOUR_LINK_ADDRESS, address);
    }
    body
}

struct StandIn {
    v4: Option<Vec<u8>>,
    v6: Option<Vec<u8>>,
    links: Vec<(i32, Vec<u8>)>,
    neighbour: Option<Vec<u8>>,
}

impl Kernel for StandIn {
    fn ask(&mut self, kind: u16, reply: u16, body: &[u8]) -> io::Result<Option<Vec<u8>>> {
        Ok(match (kind, reply) {
            (GET_ROUTE, NEW_ROUTE) => {
                let (route, bits) = match body[0] {
                    AF_INET => (&self.v4, 32),
                    AF_INET6 => (&self.v6, 128),
                    family => panic!("asked for family {family}"),
                };
                assert_eq!(body[1], bits);
                assert!(attribute(body, ROUTE_HEADER, ROUTE_DESTINATION).is_some());
                route.clone()
            }
            (GET_LINK, NEW_LINK) => {
                let number = i32::from_ne_bytes(body[4..8].try_into().unwrap());
                self.links
                    .iter()
                    .find(|(link, _)| *link == number)
                    .map(|(_, body)| body.clone())
            }
            (GET_NEIGHBOUR, NEW_NEIGHBOUR) => {
                assert_eq!(
                    attribute(body, NEIGHBOUR_HEADER, NEIGHBOUR_ADDRESS),
                    Some(GATEWAY.as_slice())
                );
                self.neighbour.clone()
            }
            other => panic!("asked {other:?}"),
        })
    }
}

fn at_home() -> StandIn {
    StandIn {
        v4: Some(route(ROUTE_UNICAST, 3, Some(&GATEWAY))),
        v6: Some(route(ROUTE_UNICAST, 3, Some(&[0xfe; 16]))),
        links: vec![
            (3, link(ETHERNET, None)),
            (7, link(NO_ADDRESS, Some(b"wireguard\0"))),
            (8, link(ETHERNET, Some(b"tun\0"))),
        ],
        neighbour: Some(neighbour(Some(&ROUTER))),
    }
}

#[test]
fn a_gateway_on_a_hardware_link_names_the_network_with_or_without_ipv6() {
    let home = Reading::Gateway {
        address: GATEWAY,
        link: ROUTER.to_vec(),
    };
    assert_eq!(read_from(&mut at_home()).unwrap(), home);
    let mut kernel = at_home();
    kernel.v6 = None;
    assert_eq!(read_from(&mut kernel).unwrap(), home);
}

#[test]
fn a_vpn_that_takes_either_familys_traffic_is_a_tunnel() {
    for number in [7, 8, 99] {
        let vpn = Some(route(ROUTE_UNICAST, number, None));
        let mut kernel = at_home();
        kernel.v4.clone_from(&vpn);
        assert_eq!(
            read_from(&mut kernel).unwrap(),
            Reading::Tunnel,
            "IPv4 through link {number}"
        );
        let mut kernel = at_home();
        kernel.v6 = vpn;
        assert_eq!(
            read_from(&mut kernel).unwrap(),
            Reading::Tunnel,
            "IPv6 through link {number}"
        );
    }
    let mut encapsulated = route(ROUTE_UNICAST, 3, Some(&GATEWAY));
    put(&mut encapsulated, ROUTE_ENCAPSULATION, &[0; 4]);
    let mut kernel = at_home();
    kernel.v4 = Some(encapsulated);
    assert_eq!(read_from(&mut kernel).unwrap(), Reading::Tunnel);
}

#[test]
fn with_no_ipv4_gateway_there_is_no_network_to_name() {
    let unreachable = 7;
    for v4 in [
        None,
        Some(route(ROUTE_UNICAST, 3, None)),
        Some(route(unreachable, 3, Some(&GATEWAY))),
    ] {
        let mut kernel = at_home();
        kernel.v4 = v4;
        assert_eq!(read_from(&mut kernel).unwrap(), Reading::Absent);
    }
    for address in [None, Some([0; 6].as_slice())] {
        let mut kernel = at_home();
        kernel.neighbour = Some(neighbour(address));
        assert_eq!(read_from(&mut kernel).unwrap(), Reading::Unnamed);
    }
    let mut kernel = at_home();
    kernel.neighbour = None;
    assert_eq!(read_from(&mut kernel).unwrap(), Reading::Unnamed);
}

#[test]
fn only_hardware_and_what_is_built_on_it_is_a_place() {
    for (hardware, kind, place) in [
        (ETHERNET, None, true),
        (ETHERNET, Some(b"bridge\0".as_slice()), true),
        (ETHERNET, Some(b"vlan\0"), true),
        (ETHERNET, Some(b"bond"), true),
        (ETHERNET, Some(b"tun\0"), false),
        (ETHERNET, Some(b"veth\0"), false),
        (ETHERNET, Some(b"vxlan\0"), false),
        (ETHERNET, Some(b"\0"), false),
        (NO_ADDRESS, None, false),
        (NO_ADDRESS, Some(b"wireguard\0"), false),
        (512, None, false),
    ] {
        assert_eq!(is_place_link(&link(hardware, kind)), place, "{hardware} {kind:?}");
    }
}

fn datagram(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut bytes = ((HEADER + body.len()) as u32).to_ne_bytes().to_vec();
    bytes.extend(kind.to_ne_bytes());
    bytes.resize(HEADER, 0);
    bytes.extend(body);
    bytes
}

#[test]
fn a_change_counts_only_when_it_can_move_the_internets_traffic() {
    let prefix = |bits: u8| {
        let mut body = route(ROUTE_UNICAST, 3, None);
        body[1] = bits;
        body
    };
    for (kind, bits, counts) in [
        (NEW_ROUTE, 0, true),
        (DELETE_ROUTE, 0, true),
        (NEW_ROUTE, 1, true),
        (NEW_ROUTE, 24, false),
        (DELETE_ROUTE, 128, false),
        (NEW_RULE, 32, true),
        (DELETE_RULE, 0, true),
    ] {
        assert_eq!(
            may_move_traffic(&datagram(kind, &prefix(bits))),
            counts,
            "{kind} /{bits}"
        );
    }
    let mut both = datagram(NEW_ROUTE, &prefix(24));
    both.extend(datagram(NEW_ROUTE, &prefix(0)));
    assert!(may_move_traffic(&both));
}

#[test]
fn a_link_counts_when_it_goes_or_comes_up_or_down_and_not_when_it_only_tells_of_itself() {
    let changed = |flags: u32| {
        let mut body = link(NO_ADDRESS, Some(b"wireguard\0"));
        body[12..16].copy_from_slice(&flags.to_ne_bytes());
        body
    };
    let running = 0x40;
    for (kind, flags, counts) in [
        (DELETE_LINK, u32::MAX, true),
        (DELETE_LINK, 0, true),
        (NEW_LINK, LINK_UP, true),
        (NEW_LINK, LINK_UP | running, true),
        (NEW_LINK, running, false),
        (NEW_LINK, 0, false),
    ] {
        assert_eq!(
            may_move_traffic(&datagram(kind, &changed(flags))),
            counts,
            "{kind} {flags:#x}"
        );
    }
}

#[test]
fn this_machines_own_kernel_answers() {
    read().unwrap();
    Changes::open().unwrap();
}

proptest! {
    #[test]
    fn any_bytes_are_read_to_their_end(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        prop_assert!(messages(&bytes).count() <= bytes.len() / HEADER);
        prop_assert!(attributes(&bytes).count() <= bytes.len() / 4);
        may_move_traffic(&bytes);
        read_route(&bytes);
        is_place_link(&bytes);
        read_link_address(&bytes);
    }

    #[test]
    fn attributes_are_read_as_they_were_written(
        written in prop::collection::vec((0u16..100, prop::collection::vec(any::<u8>(), 0..20)), 0..8),
    ) {
        let mut bytes = Vec::new();
        for (kind, value) in &written {
            put(&mut bytes, *kind, value);
        }
        let read: Vec<_> = attributes(&bytes).map(|(kind, value)| (kind, value.to_vec())).collect();
        prop_assert_eq!(read, written);
    }
}

#[test]
fn an_error_that_passes_is_an_error_and_any_other_means_there_is_nothing() {
    let datagram = |kind: u16, number: u32, body: &[u8]| {
        let mut bytes = ((HEADER + body.len()) as u32).to_ne_bytes().to_vec();
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(0u16.to_ne_bytes());
        bytes.extend(number.to_ne_bytes());
        bytes.extend(0u32.to_ne_bytes());
        bytes.extend(body);
        bytes
    };
    let refused = |errno: Errno| datagram(ERROR, 7, &(-errno.raw_os_error()).to_ne_bytes());
    for errno in [Errno::NOMEM, Errno::NOBUFS, Errno::AGAIN, Errno::BUSY] {
        assert!(answer_in(&refused(errno), 7, NEW_ROUTE).unwrap().is_err(), "{errno:?}");
    }
    for errno in [
        Errno::NETUNREACH,
        Errno::HOSTUNREACH,
        Errno::NOENT,
        Errno::OPNOTSUPP,
        Errno::INVAL,
    ] {
        assert_eq!(
            answer_in(&refused(errno), 7, NEW_ROUTE).unwrap().unwrap(),
            None,
            "{errno:?}"
        );
    }
    assert_eq!(
        answer_in(&datagram(NEW_ROUTE, 7, b"abcd"), 7, NEW_ROUTE)
            .unwrap()
            .unwrap()
            .unwrap(),
        b"abcd"
    );
    assert!(
        answer_in(&refused(Errno::NOMEM), 8, NEW_ROUTE).is_none(),
        "the answer to another question"
    );
}
