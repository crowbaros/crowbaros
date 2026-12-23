// SPDX-License-Identifier: MIT
//! The system calls a command in a copy is refused, as a program `bwrap`
//! loads.
//!
//! No namespace holds these back:
//!
//! - `keyctl`, `add_key` and `request_key` reach the keys of the person's
//!   session.
//! - A core limit other than the one [`isolation`](super::isolation) sets lets
//!   a crash start the machine's own core handler, so none can be set. The
//!   answer is `EINVAL`, the one programs that turn their own cores off accept.
//! - A socket of any family but those of [`SOCKETS`] is not held to the
//!   command's own network. One of `AF_VSOCK` reaches the machine that runs
//!   this one.
//! - `io_uring_setup` gives a ring, which opens sockets unseen by a filter.
//! - Btrfs's own requests can make a folder read-only in a way the person's
//!   account cannot undo, so the copy could not be discarded. The ones that
//!   share a file's blocks work on other disks too and are allowed.
//! - `bpf`, `perf_event_open` and `userfaultfd` have no use in a change to the
//!   system, and mistakes in them have often let a program into the kernel.
//!
//! The kernel also runs its own `modprobe`, as the machine's root, when a
//! program with no capability asks for something it may have a module for, and
//! the module stays loaded. The answer to each is one a kernel without that
//! part gives, so programs go on:
//!
//! - A socket of a type and protocol that are not together in [`SOCKETS`].
//!   Others of netlink also load modules by the messages they are sent, so
//!   `NETLINK_ROUTE` is the only one there.
//! - The requests for bridges and VLANs, [`BRIDGES`], on any socket.
//! - `TIOCSETD`, which names a line discipline by its number.
//! - `TCP_ULP`. It loads `tls` only for a program with a capability, but where
//!   `tls` is loaded already, its sockets load the cipher they ask for.
//! - `TCP_AO_ADD_KEY`, which loads the hash it names.
//!
//! One way is left in Linux 6.18, as far as is known. The `RTM_GETTFILTER`
//! message to a `NETLINK_ROUTE` socket loads the traffic classifier it names
//! (`net-cls-*`), and a filter cannot read a message.
//!
//! The kernel takes the low half of every argument compared here, so the
//! filter does too. The one exception is a pointer, which `prlimit64` takes.
//!
//! A call through another architecture or x32 has other numbers, so every one
//! is refused.

use libc::{
    AF_INET, AF_INET6, AF_NETLINK, AF_UNIX, IPPROTO_ICMP, IPPROTO_ICMPV6, IPPROTO_IP, IPPROTO_TCP, IPPROTO_UDP,
    NETLINK_ROUTE, SOCK_DGRAM, SOCK_RAW, SOCK_SEQPACKET, SOCK_STREAM, c_int,
};
use libc::{BPF_ABS, BPF_ALU, BPF_AND, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W};
use libc::{
    EAFNOSUPPORT, EINVAL, ENOPKG, ENOPROTOOPT, EPERM, EPROTONOSUPPORT, RLIMIT_CORE, SECCOMP_RET_ALLOW,
    SECCOMP_RET_ERRNO, TCP_ULP,
};

const X86_64: u32 = 0xc000_003e;
const X32: u32 = 0x4000_0000;
const CALLS: [libc::c_long; 7] = [
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_io_uring_setup,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
];
type Protocols = &'static [c_int];
type Types = &'static [(c_int, Protocols)];
const UNIX: Protocols = &[0, AF_UNIX];
const SOCKETS: [(c_int, Types); 4] = [
    (
        AF_UNIX,
        &[
            (SOCK_STREAM, UNIX),
            (SOCK_DGRAM, UNIX),
            (SOCK_SEQPACKET, UNIX),
            (SOCK_RAW, UNIX),
        ],
    ),
    (
        AF_INET,
        &[
            (SOCK_STREAM, &[IPPROTO_IP, IPPROTO_TCP]),
            (SOCK_DGRAM, &[IPPROTO_IP, IPPROTO_UDP, IPPROTO_ICMP]),
        ],
    ),
    (
        AF_INET6,
        &[
            (SOCK_STREAM, &[IPPROTO_IP, IPPROTO_TCP]),
            (SOCK_DGRAM, &[IPPROTO_IP, IPPROTO_UDP, IPPROTO_ICMPV6]),
        ],
    ),
    (
        AF_NETLINK,
        &[(SOCK_RAW, &[NETLINK_ROUTE]), (SOCK_DGRAM, &[NETLINK_ROUTE])],
    ),
];
const SOCKET_TYPE: u32 = 0xf;
const TCP_AO_ADD_KEY: c_int = 38;
const TIOCSETD: u32 = libc::TIOCSETD as u32;
const SIOCGIFVLAN: u32 = 0x8982;
const SIOCSIFVLAN: u32 = 0x8983;
const SIOCBRADDBR: u32 = 0x89a0;
const SIOCBRDELBR: u32 = 0x89a1;
const SIOCBRADDIF: u32 = 0x89a2;
const SIOCBRDELIF: u32 = 0x89a3;
const BRIDGES: [u32; 8] = [
    libc::SIOCGIFBR as u32,
    libc::SIOCSIFBR as u32,
    SIOCBRADDBR,
    SIOCBRDELBR,
    SIOCBRADDIF,
    SIOCBRDELIF,
    SIOCGIFVLAN,
    SIOCSIFVLAN,
];
const BTRFS: u32 = 0x9400;
const FICLONE: u32 = 9;
const FICLONERANGE: u32 = 13;
const FIDEDUPERANGE: u32 = 54;

const LOAD: u32 = BPF_LD | BPF_W | BPF_ABS;
const KEEP: u32 = BPF_ALU | BPF_AND | BPF_K;
const EQUAL: u32 = BPF_JMP | BPF_JEQ | BPF_K;
const AT_LEAST: u32 = BPF_JMP | BPF_JGE | BPF_K;
const NUMBER: u32 = 0;
const ARCHITECTURE: u32 = 4;
const FIRST: u32 = 16;
const SECOND: u32 = 24;
const THIRD: u32 = 32;
const THIRD_HIGH: u32 = 36;

#[derive(Clone, Copy)]
struct Step {
    code: u32,
    skip_if: u8,
    skip_unless: u8,
    value: u32,
}

const fn step(code: u32, value: u32) -> Step {
    jump(code, value, 0, 0)
}

const fn jump(code: u32, value: u32, skip_if: u8, skip_unless: u8) -> Step {
    Step {
        code,
        skip_if,
        skip_unless,
        value,
    }
}

const fn refuse(error: c_int) -> Step {
    step(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | error as u32)
}

const ALLOW: Step = step(BPF_RET | BPF_K, SECCOMP_RET_ALLOW);

fn none(refused: impl IntoIterator<Item = u32>, error: c_int) -> impl Iterator<Item = Step> {
    refused
        .into_iter()
        .flat_map(move |value| [jump(EQUAL, value, 0, 1), refuse(error)])
}

fn only(allowed: &[u32], error: c_int) -> impl Iterator<Item = Step> {
    let equal = |(before, value): (usize, &u32)| jump(EQUAL, *value, (allowed.len() - before) as u8, 0);
    allowed.iter().enumerate().map(equal).chain([refuse(error), ALLOW])
}

fn when(value: u32, then: Vec<Step>) -> impl Iterator<Item = Step> {
    [jump(EQUAL, value, 0, then.len() as u8)].into_iter().chain(then)
}

fn sockets() -> Vec<Step> {
    let mut steps = vec![step(LOAD, FIRST)];
    for (family, types) in SOCKETS {
        let mut of_family = vec![step(LOAD, SECOND), step(KEEP, SOCKET_TYPE)];
        for (kind, protocols) in types {
            let protocols: Vec<_> = protocols.iter().map(|protocol| *protocol as u32).collect();
            let mut of_type = vec![step(LOAD, THIRD)];
            of_type.extend(only(&protocols, EPROTONOSUPPORT));
            of_family.extend(when(*kind as u32, of_type));
        }
        of_family.push(refuse(EPROTONOSUPPORT));
        steps.extend(when(family as u32, of_family));
    }
    steps.push(refuse(EAFNOSUPPORT));
    steps
}

/// The filter, or `None` on an architecture whose calls it does not know.
pub(super) fn program() -> Option<Vec<u8>> {
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    let mut steps = vec![
        step(LOAD, ARCHITECTURE),
        jump(EQUAL, X86_64, 1, 0),
        refuse(EPERM),
        step(LOAD, NUMBER),
        jump(AT_LEAST, X32, 0, 1),
        refuse(EPERM),
    ];
    steps.extend(none(CALLS.map(|call| call as u32), EPERM));
    let mut ioctl = vec![step(LOAD, SECOND)];
    ioctl.extend(none([TIOCSETD], EINVAL));
    ioctl.extend(none(BRIDGES, ENOPKG));
    ioctl.extend([
        step(KEEP, 0xff00),
        jump(EQUAL, BTRFS, 1, 0),
        ALLOW,
        step(LOAD, SECOND),
        step(KEEP, 0xff),
    ]);
    ioctl.extend(only(&[FICLONE, FICLONERANGE, FIDEDUPERANGE], EPERM));
    let mut setsockopt = vec![
        step(LOAD, SECOND),
        jump(EQUAL, IPPROTO_TCP as u32, 1, 0),
        ALLOW,
        step(LOAD, THIRD),
    ];
    setsockopt.extend(none([TCP_ULP as u32, TCP_AO_ADD_KEY as u32], ENOPROTOOPT));
    setsockopt.push(ALLOW);
    let mut setrlimit = vec![step(LOAD, FIRST)];
    setrlimit.extend(none([RLIMIT_CORE], EINVAL));
    setrlimit.push(ALLOW);
    let prlimit = vec![
        step(LOAD, SECOND),
        jump(EQUAL, RLIMIT_CORE, 1, 0),
        ALLOW,
        step(LOAD, THIRD),
        jump(EQUAL, 0, 0, 2),
        step(LOAD, THIRD_HIGH),
        jump(EQUAL, 0, 1, 0),
        refuse(EINVAL),
        ALLOW,
    ];
    steps.push(jump(EQUAL, libc::SYS_socket as u32, 1, 0));
    for (call, rest) in [
        (libc::SYS_socketpair, sockets()),
        (libc::SYS_ioctl, ioctl),
        (libc::SYS_setsockopt, setsockopt),
        (libc::SYS_setrlimit, setrlimit),
        (libc::SYS_prlimit64, prlimit),
    ] {
        steps.extend(when(call as u32, rest));
    }
    steps.push(ALLOW);
    let encode = |step: &Step| {
        let [first, second] = (step.code as u16).to_ne_bytes();
        let [a, b, c, d] = step.value.to_ne_bytes();
        [first, second, step.skip_if, step.skip_unless, a, b, c, d]
    };
    Some(steps.iter().flat_map(encode).collect())
}
