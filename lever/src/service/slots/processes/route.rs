use linux_raw_sys::netlink::{
    NLM_F_REQUEST, NLMSG_ERROR,
    rtattr_type_t::{RTA_DPORT, RTA_IP_PROTO, RTA_SPORT},
};
use rustix::net::netlink::SocketAddrNetlink;
use rustix::net::{self, AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const HEADER: usize = 16;
const ROUTE: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Route {
    Found(Option<IpAddr>),
    Local,
    Gone,
}

fn attribute(request: &mut Vec<u8>, kind: u16, value: &[u8]) {
    request.extend_from_slice(&(value.len() as u16 + 4).to_ne_bytes());
    request.extend_from_slice(&kind.to_ne_bytes());
    request.extend_from_slice(value);
    request.resize(request.len().next_multiple_of(4), 0);
}

fn address(request: &mut Vec<u8>, kind: u16, ip: IpAddr) {
    match ip {
        IpAddr::V4(v4) => attribute(request, kind, &v4.octets()),
        IpAddr::V6(v6) => attribute(request, kind, &v6.octets()),
    }
}

fn query(peer: SocketAddr, source: Option<SocketAddr>) -> Vec<u8> {
    let mut request = vec![0; HEADER + ROUTE];
    request[4..6].copy_from_slice(&libc::RTM_GETROUTE.to_ne_bytes());
    request[6..8].copy_from_slice(&(NLM_F_REQUEST as u16).to_ne_bytes());
    request[HEADER] = if peer.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 } as u8;
    request[HEADER + 1] = if peer.is_ipv4() { 32 } else { 128 };
    address(&mut request, libc::RTA_DST, peer.ip());
    attribute(&mut request, RTA_IP_PROTO as u16, &[libc::IPPROTO_TCP as u8]);
    attribute(&mut request, RTA_DPORT as u16, &peer.port().to_be_bytes());
    if let Some(local) = source {
        request[HEADER + 2] = request[HEADER + 1];
        address(&mut request, libc::RTA_SRC, local.ip());
        attribute(&mut request, RTA_SPORT as u16, &local.port().to_be_bytes());
    }
    let size = request.len() as u32;
    request[..4].copy_from_slice(&size.to_ne_bytes());
    request
}

fn reply(data: &[u8], request: &[u8]) -> Option<Route> {
    let size = u32::from_ne_bytes(data.get(..4)?.try_into().ok()?) as usize;
    if size != data.len() {
        return None;
    }
    let kind = u16::from_ne_bytes(data.get(4..6)?.try_into().ok()?);
    let payload = data.get(HEADER..)?;
    if u32::from(kind) == NLMSG_ERROR {
        if payload.get(4..4 + request.len())? != request {
            return None;
        }
        let code = i32::from_ne_bytes(payload.get(..4)?.try_into().ok()?).checked_neg()?;
        return matches!(
            code,
            libc::ENETUNREACH | libc::EHOSTUNREACH | libc::EADDRNOTAVAIL | libc::EINVAL
        )
        .then_some(Route::Gone);
    }
    if kind != libc::RTM_NEWROUTE || payload.first()? != request.get(HEADER)? {
        return None;
    }
    let mut attrs = payload.get(ROUTE..)?;
    let local = match payload[7] {
        libc::RTN_LOCAL => true,
        libc::RTN_UNICAST => false,
        _ => return None,
    };
    let mut preferred = None;
    while !attrs.is_empty() {
        let len = usize::from(u16::from_ne_bytes(attrs.get(..2)?.try_into().ok()?));
        let kind = u16::from_ne_bytes(attrs.get(2..4)?.try_into().ok()?);
        let value = attrs.get(4..len)?;
        if kind == libc::RTA_PREFSRC {
            let ip = match i32::from(payload[0]) {
                libc::AF_INET => Ipv4Addr::from(<[u8; 4]>::try_from(value).ok()?).into(),
                libc::AF_INET6 => Ipv6Addr::from(<[u8; 16]>::try_from(value).ok()?).into(),
                _ => return None,
            };
            if preferred.replace(ip).is_some() {
                return None;
            }
        }
        attrs = attrs.get(len.next_multiple_of(4)..)?;
    }
    Some(if local { Route::Local } else { Route::Found(preferred) })
}

pub(super) fn lookup(peer: SocketAddr, source: Option<SocketAddr>) -> Option<Route> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let socket = net::socket_with(AddressFamily::NETLINK, SocketType::DGRAM, flags, None).ok()?;
    let kernel = SocketAddrNetlink::new(0, 0);
    let request = query(peer, source);
    net::sendto(&socket, &request, SendFlags::empty(), &kernel).ok()?;
    let mut buffer = [0_u8; 4096];
    let (read, size, sender) = net::recvfrom(&socket, &mut buffer[..], RecvFlags::TRUNC).ok()?;
    if read != size || SocketAddrNetlink::try_from(sender?).ok()? != kernel {
        return None;
    }
    reply(&buffer[..read], &request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn set_length(data: &mut [u8]) {
        let length = data.len() as u32;
        data[..4].copy_from_slice(&length.to_ne_bytes());
    }

    proptest! {
        #[test]
        fn the_kernel_must_return_a_complete_route_with_the_right_family(ip in any::<IpAddr>()) {
            let request = query(SocketAddr::new(ip, 443), None);
            let mut data = request.clone();
            data[4..6].copy_from_slice(&libc::RTM_NEWROUTE.to_ne_bytes());
            data[HEADER + 7] = libc::RTN_UNICAST;
            prop_assert_eq!(reply(&data, &request), Some(Route::Found(None)));
            address(&mut data, libc::RTA_PREFSRC, ip);
            set_length(&mut data);
            prop_assert_eq!(reply(&data, &request), Some(Route::Found(Some(ip))));
            for end in 0..data.len() {
                prop_assert_eq!(reply(&data[..end], &request), None);
            }
            data[HEADER] ^= 1;
            prop_assert_eq!(reply(&data, &request), None);
            data[HEADER] ^= 1;
            data[HEADER + 7] = libc::RTN_LOCAL;
            prop_assert_eq!(reply(&data, &request), Some(Route::Local));
            data[HEADER + 7] = libc::RTN_BROADCAST;
            prop_assert_eq!(reply(&data, &request), None);
            data[HEADER + 7] = libc::RTN_UNICAST;
            address(&mut data, libc::RTA_PREFSRC, ip);
            set_length(&mut data);
            prop_assert_eq!(reply(&data, &request), None);
        }

        #[test]
        fn corrupted_attributes_do_not_establish_a_route(size in any::<u16>()) {
            let request = query("192.0.2.1:443".parse().unwrap(), None);
            let mut data = request[..HEADER + ROUTE].to_vec();
            data[4..6].copy_from_slice(&libc::RTM_NEWROUTE.to_ne_bytes());
            data[HEADER + 7] = libc::RTN_UNICAST;
            attribute(&mut data, libc::RTA_PREFSRC, &[192, 0, 2, 2]);
            set_length(&mut data);
            data[HEADER + ROUTE..][..2].copy_from_slice(&size.to_ne_bytes());
            prop_assert_eq!(reply(&data, &request).is_some(), size == 8);
        }
    }

    #[test]
    fn only_a_route_error_for_this_query_can_mean_the_path_is_gone() {
        let peer = "192.0.2.1:443".parse().unwrap();
        let request = query(peer, Some("192.0.2.2:12345".parse().unwrap()));
        for code in [
            libc::ENETUNREACH,
            libc::EHOSTUNREACH,
            libc::EADDRNOTAVAIL,
            libc::EINVAL,
            libc::EPERM,
            libc::EACCES,
            libc::EINTR,
            libc::ENOBUFS,
            0,
            i32::MIN,
        ] {
            let mut data = vec![0; HEADER];
            data[4..6].copy_from_slice(&(NLMSG_ERROR as u16).to_ne_bytes());
            data.extend_from_slice(&code.wrapping_neg().to_ne_bytes());
            data.extend_from_slice(&request);
            set_length(&mut data);
            let gone = matches!(
                code,
                libc::ENETUNREACH | libc::EHOSTUNREACH | libc::EADDRNOTAVAIL | libc::EINVAL
            );
            assert_eq!(reply(&data, &request), gone.then_some(Route::Gone));
            assert_eq!(reply(&data, &query(peer, None)), None);
            for end in 0..data.len() {
                assert_eq!(reply(&data[..end], &request), None);
            }
        }
    }
}
