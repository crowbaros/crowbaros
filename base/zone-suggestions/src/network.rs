// SPDX-License-Identifier: MIT
//! Which network the machine's traffic goes through, asked of the kernel over
//! netlink. The kernel is asked where it would send a packet to an address set
//! aside for documentation, and sends none, so its answer follows policy
//! routing and split routes as a VPN sets them. Only a gateway on Ethernet or
//! Wi-Fi hardware, or a bridge, VLAN or bond over it, is a place. Its address
//! and link address are what name the network. A tunnel that takes either
//! family's traffic counts for both. Of the changes the kernel tells of, those
//! to its rules, to routes wide enough to carry the internet's traffic, and of
//! a link that goes, comes up or goes down count. The kernel drops the IPv4
//! routes through a link that goes without a word of them.

use rustix::io::Errno;
use rustix::net::netlink::SocketAddrNetlink;
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};
use std::io;
use std::os::fd::OwnedFd;
use std::time::Duration;

const DOCUMENTATION_V4: [u8; 4] = [192, 0, 2, 1];
const DOCUMENTATION_V6: [u8; 16] = [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

const REQUEST: u16 = 1;
const ERROR: u16 = 2;
const NEW_LINK: u16 = 16;
const DELETE_LINK: u16 = 17;
const GET_LINK: u16 = 18;
const NEW_ROUTE: u16 = 24;
const DELETE_ROUTE: u16 = 25;
const GET_ROUTE: u16 = 26;
const NEW_NEIGHBOUR: u16 = 28;
const GET_NEIGHBOUR: u16 = 30;
const NEW_RULE: u16 = 32;
const DELETE_RULE: u16 = 33;

const HEADER: usize = 16;
const ROUTE_HEADER: usize = 12;
const LINK_HEADER: usize = 16;
const NEIGHBOUR_HEADER: usize = 12;

const ROUTE_DESTINATION: u16 = 1;
const ROUTE_LINK: u16 = 4;
const ROUTE_GATEWAY: u16 = 5;
const ROUTE_ENCAPSULATION: u16 = 22;
const ROUTE_UNICAST: u8 = 1;
const LINK_INFO: u16 = 18;
const LINK_INFO_KIND: u16 = 1;
const LINK_ETHERNET: u16 = 1;
const LINK_UP: u32 = 1;
const NEIGHBOUR_ADDRESS: u16 = 1;
const NEIGHBOUR_LINK_ADDRESS: u16 = 2;

const LINKS: u32 = 0x1;
const V4_ROUTES: u32 = 0x40;
const V4_RULES: u32 = 0x80;
const V6_ROUTES: u32 = 0x400;
const V6_RULES: u32 = 1 << 18;
const LONGEST_WIDE_PREFIX: u8 = 8;

const ANSWER_TIME: Duration = Duration::from_secs(2);
const BUFFER: usize = 64 * 1024;

const PLACE_KINDS: [&[u8]; 4] = [b"bridge", b"vlan", b"bond", b"team"];

/// Where the machine's traffic goes, before its network has a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    Absent,
    Tunnel,
    Unnamed,
    Gateway { address: [u8; 4], link: Vec<u8> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Route {
    link: i32,
    gateway: Option<Vec<u8>>,
    encapsulated: bool,
}

fn word(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn long(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn padded(length: usize) -> usize {
    length.next_multiple_of(4)
}

fn messages(mut bytes: &[u8]) -> impl Iterator<Item = (u16, u32, &[u8])> {
    std::iter::from_fn(move || {
        let length = usize::try_from(long(bytes, 0)?).ok()?;
        let body = bytes.get(HEADER..length)?;
        let message = (word(bytes, 4)?, long(bytes, 8)?, body);
        bytes = bytes.get(padded(length)..).unwrap_or_default();
        Some(message)
    })
}

fn attributes(mut bytes: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    const KIND: u16 = 0x3fff;
    std::iter::from_fn(move || {
        let length = usize::from(word(bytes, 0)?);
        let value = bytes.get(4..length)?;
        let attribute = (word(bytes, 2)? & KIND, value);
        bytes = bytes.get(padded(length)..).unwrap_or_default();
        Some(attribute)
    })
}

fn attribute(bytes: &[u8], header: usize, kind: u16) -> Option<&[u8]> {
    attributes(bytes.get(header..)?)
        .find(|(found, _)| *found == kind)
        .map(|(_, value)| value)
}

fn read_route(body: &[u8]) -> Option<Route> {
    if *body.get(7)? != ROUTE_UNICAST {
        return None;
    }
    let link = attribute(body, ROUTE_HEADER, ROUTE_LINK)?;
    Some(Route {
        link: i32::from_ne_bytes(link.try_into().ok()?),
        gateway: attribute(body, ROUTE_HEADER, ROUTE_GATEWAY).map(<[u8]>::to_vec),
        encapsulated: attribute(body, ROUTE_HEADER, ROUTE_ENCAPSULATION).is_some(),
    })
}

fn is_place_link(body: &[u8]) -> bool {
    if word(body, 2) != Some(LINK_ETHERNET) {
        return false;
    }
    let kind = attribute(body, LINK_HEADER, LINK_INFO).and_then(|info| attribute(info, 0, LINK_INFO_KIND));
    kind.is_none_or(|kind| {
        let name = kind.split(|byte| *byte == 0).next().unwrap_or_default();
        PLACE_KINDS.contains(&name)
    })
}

fn read_link_address(body: &[u8]) -> Option<Vec<u8>> {
    attribute(body, NEIGHBOUR_HEADER, NEIGHBOUR_LINK_ADDRESS)
        .filter(|address| address.iter().any(|byte| *byte != 0))
        .map(<[u8]>::to_vec)
}

fn may_move_traffic(datagram: &[u8]) -> bool {
    messages(datagram).any(|(kind, _, body)| match kind {
        NEW_RULE | DELETE_RULE | DELETE_LINK => true,
        NEW_LINK => long(body, 12).is_some_and(|changed| changed & LINK_UP != 0),
        NEW_ROUTE | DELETE_ROUTE => body.get(1).is_some_and(|prefix| *prefix <= LONGEST_WIDE_PREFIX),
        _ => false,
    })
}

trait Kernel {
    fn ask(&mut self, kind: u16, reply: u16, body: &[u8]) -> io::Result<Option<Vec<u8>>>;
}

fn put(body: &mut Vec<u8>, kind: u16, value: &[u8]) {
    body.extend((value.len() as u16 + 4).to_ne_bytes());
    body.extend(kind.to_ne_bytes());
    body.extend(value);
    body.resize(padded(body.len()), 0);
}

fn route_to(kernel: &mut impl Kernel, family: u8, address: &[u8]) -> io::Result<Option<Route>> {
    let mut body = vec![0; ROUTE_HEADER];
    body[0] = family;
    body[1] = address.len() as u8 * 8;
    put(&mut body, ROUTE_DESTINATION, address);
    Ok(kernel.ask(GET_ROUTE, NEW_ROUTE, &body)?.as_deref().and_then(read_route))
}

fn leads_to_a_place(kernel: &mut impl Kernel, route: &Route) -> io::Result<bool> {
    let mut body = vec![0; LINK_HEADER];
    body[4..8].copy_from_slice(&route.link.to_ne_bytes());
    let link = kernel.ask(GET_LINK, NEW_LINK, &body)?;
    Ok(!route.encapsulated && link.as_deref().is_some_and(is_place_link))
}

fn link_address(kernel: &mut impl Kernel, link: i32, gateway: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut body = vec![0; NEIGHBOUR_HEADER];
    body[0] = AF_INET;
    body[4..8].copy_from_slice(&link.to_ne_bytes());
    put(&mut body, NEIGHBOUR_ADDRESS, gateway);
    Ok(kernel
        .ask(GET_NEIGHBOUR, NEW_NEIGHBOUR, &body)?
        .as_deref()
        .and_then(read_link_address))
}

fn read_from(kernel: &mut impl Kernel) -> io::Result<Reading> {
    let Some(route) = route_to(kernel, AF_INET, &DOCUMENTATION_V4)? else {
        return Ok(Reading::Absent);
    };
    if !leads_to_a_place(kernel, &route)? {
        return Ok(Reading::Tunnel);
    }
    if let Some(route) = route_to(kernel, AF_INET6, &DOCUMENTATION_V6)?
        && !leads_to_a_place(kernel, &route)?
    {
        return Ok(Reading::Tunnel);
    }
    let Some(address) = route.gateway.and_then(|gateway| <[u8; 4]>::try_from(gateway).ok()) else {
        return Ok(Reading::Absent);
    };
    Ok(match link_address(kernel, route.link, &address)? {
        Some(link) => Reading::Gateway { address, link },
        None => Reading::Unnamed,
    })
}

fn socket(groups: u32) -> io::Result<OwnedFd> {
    let socket = rustix::net::socket_with(AddressFamily::NETLINK, SocketType::DGRAM, SocketFlags::CLOEXEC, None)?;
    rustix::net::bind(&socket, &SocketAddrNetlink::new(0, groups))?;
    Ok(socket)
}

struct Netlink {
    socket: OwnedFd,
    asked: u32,
}

impl Netlink {
    fn open() -> io::Result<Self> {
        let socket = socket(0)?;
        set_socket_timeout(&socket, Timeout::Recv, Some(ANSWER_TIME))?;
        Ok(Self { socket, asked: 0 })
    }
}

fn answer_in(datagram: &[u8], asked: u32, reply: u16) -> Option<io::Result<Option<Vec<u8>>>> {
    messages(datagram)
        .filter(|(_, number, _)| *number == asked)
        .find_map(|(kind, _, body)| match kind {
            ERROR => Some(refusal(body)),
            kind if kind == reply => Some(Ok(Some(body.to_vec()))),
            _ => None,
        })
}

/// What the kernel's error answer means: that what was asked for is not
/// there, unless the error is one that passes.
fn refusal(body: &[u8]) -> io::Result<Option<Vec<u8>>> {
    const PASSING: [Errno; 5] = [Errno::NOMEM, Errno::NOBUFS, Errno::AGAIN, Errno::BUSY, Errno::INTR];
    let code = long(body, 0).map_or(0, |code| code.cast_signed().wrapping_neg());
    match PASSING.into_iter().find(|errno| errno.raw_os_error() == code) {
        Some(errno) => Err(errno.into()),
        None => Ok(None),
    }
}

impl Kernel for Netlink {
    fn ask(&mut self, kind: u16, reply: u16, body: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.asked += 1;
        let mut request = Vec::with_capacity(HEADER + body.len());
        request.extend(((HEADER + body.len()) as u32).to_ne_bytes());
        request.extend(kind.to_ne_bytes());
        request.extend(REQUEST.to_ne_bytes());
        request.extend(self.asked.to_ne_bytes());
        request.extend(0u32.to_ne_bytes());
        request.extend(body);
        rustix::net::sendto(
            &self.socket,
            &request,
            SendFlags::empty(),
            &SocketAddrNetlink::new(0, 0),
        )?;
        let mut buffer = vec![0; BUFFER];
        loop {
            let (length, _) = match rustix::net::recv(&self.socket, &mut buffer, RecvFlags::empty()) {
                Err(Errno::INTR) => continue,
                received => received?,
            };
            if let Some(answer) = answer_in(&buffer[..length], self.asked, reply) {
                return answer;
            }
        }
    }
}

/// Reads where the machine's traffic goes now.
pub(crate) fn read() -> io::Result<Reading> {
    read_from(&mut Netlink::open()?)
}

/// The kernel's word of each change to its routes and links.
pub(crate) struct Changes {
    socket: OwnedFd,
    buffer: Vec<u8>,
}

impl Changes {
    pub(crate) fn open() -> io::Result<Self> {
        Ok(Self {
            socket: socket(LINKS | V4_ROUTES | V4_RULES | V6_ROUTES | V6_RULES)?,
            buffer: vec![0; BUFFER],
        })
    }

    /// Waits for a change that may mean another network. Changes the kernel
    /// had to drop count as one.
    pub(crate) fn wait(&mut self) -> io::Result<()> {
        loop {
            match rustix::net::recv(&self.socket, &mut self.buffer, RecvFlags::empty()) {
                Ok((length, _)) if may_move_traffic(&self.buffer[..length]) => return Ok(()),
                Ok(_) | Err(Errno::INTR) => {}
                Err(Errno::NOBUFS) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests;
