use super::super::isolation::HELD_BACK;
use super::super::*;
use super::fixture::{Fixture, set_mode};
use super::isolated::{alone, command, run};
use proptest::prelude::*;
use std::fs;
use std::process::Stdio;

const EPERM: u32 = libc::EPERM as u32;
const EAFNOSUPPORT: u32 = libc::EAFNOSUPPORT as u32;
const EPROTONOSUPPORT: u32 = libc::EPROTONOSUPPORT as u32;
const ENOPROTOOPT: u32 = libc::ENOPROTOOPT as u32;
const ENOPKG: u32 = libc::ENOPKG as u32;
const EINVAL: u32 = libc::EINVAL as u32;
const X32: u32 = 0x4000_0000;
const NATIVE: u32 = 0xc000_003e;
const SYSCALL: [u8; 2] = [0x0f, 0x05];
const INTERRUPT: [u8; 2] = [0xcd, 0x80];
const FICLONE: u32 = 0x4004_9409;
const TIOCSETD: u32 = 0x5423;
const BRIDGES: [u32; 8] = [0x8940, 0x8941, 0x8982, 0x8983, 0x89a0, 0x89a1, 0x89a2, 0x89a3];
const TCP: u32 = 6;
const TCP_LOADS: [u32; 2] = [31, 38];
const SOCKETS: [(u32, &[u32], &[u32]); 6] = [
    (1, &[1, 2, 3, 5], &[0, 1]),
    (2, &[1], &[0, 6]),
    (2, &[2], &[0, 17, 1]),
    (10, &[1], &[0, 6]),
    (10, &[2], &[0, 17, 58]),
    (16, &[2, 3], &[0]),
];
const HIGH: u64 = 1 << 32;
const NO_FILE: u64 = u32::MAX as u64;

fn program(enter: [u8; 2], call: u32, words: [u64; 3]) -> Vec<u8> {
    let mut code = vec![0xb8];
    code.extend(call.to_le_bytes());
    for (register, word) in [0xbf, 0xbe, 0xba].into_iter().zip(words) {
        code.extend([0x48, register]);
        code.extend(word.to_le_bytes());
    }
    code.extend(enter);
    code.extend([0xf7, 0xd8, 0x89, 0xc7, 0xb8, 60, 0, 0, 0]);
    code.extend(SYSCALL);
    let size = 120 + code.len() as u64;
    let mut file = b"\x7fELF\x02\x01\x01".to_vec();
    file.resize(16, 0);
    file.extend([2, 0, 62, 0, 1, 0, 0, 0]);
    file.extend([0x40_0078_u64, 64, 0].into_iter().flat_map(u64::to_le_bytes));
    file.extend([0, 0, 0, 0, 64, 0, 56, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    file.extend([1, 0, 0, 0, 5, 0, 0, 0]);
    let load = [0, 0x40_0000, 0x40_0000, size, size, 0x1000];
    file.extend(load.into_iter().flat_map(u64::to_le_bytes));
    file.extend(code);
    file
}

fn answer(fixture: &Fixture, id: &str, enter: [u8; 2], call: libc::c_long, words: [u64; 3]) -> i32 {
    let path = fixture.root_of(id).join("usr/bin/call");
    fs::write(&path, program(enter, u32::try_from(call).unwrap(), words)).unwrap();
    set_mode(&path, 0o755);
    run(fixture, &command(id, &["/usr/bin/call"]))
        .unwrap()
        .exit_status
        .unwrap()
}

#[test]
fn a_command_in_a_copy_is_refused_the_calls_no_namespace_holds() {
    if !cfg!(target_arch = "x86_64") || !alone("calls::a_command_in_a_copy_is_refused_the_calls_no_namespace_holds") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let answer = |enter, call, words| answer(&fixture, &id, enter, call, words);
    let session = u64::from((-3_i32).cast_unsigned());
    for (name, call, words) in [
        ("keyctl", libc::SYS_keyctl, [0, session, 0]),
        ("add_key", libc::SYS_add_key, [0; 3]),
        ("request_key", libc::SYS_request_key, [0; 3]),
        ("io_uring_setup", libc::SYS_io_uring_setup, [1, 0, 0]),
        ("bpf", libc::SYS_bpf, [0; 3]),
        ("perf_event_open", libc::SYS_perf_event_open, [0; 3]),
        ("userfaultfd", libc::SYS_userfaultfd, [1, 0, 0]),
        ("a new subvolume", libc::SYS_ioctl, [NO_FILE, 0x5000_940e, 0]),
        ("a snapshot", libc::SYS_ioctl, [NO_FILE, 0x5000_9417, 0]),
        ("a read-only subvolume", libc::SYS_ioctl, [NO_FILE, 0x4008_941a, 0]),
        ("x32", 0x4000_0000 | libc::SYS_getppid, [0; 3]),
    ] {
        assert_eq!(answer(SYSCALL, call, words), libc::EPERM, "{name}");
    }
    assert_eq!(answer(INTERRUPT, 64, [0; 3]), libc::EPERM, "the 32-bit getppid");
    for (limit, refused) in [(libc::RLIMIT_CORE, libc::EINVAL), (libc::RLIMIT_CPU, libc::EFAULT)] {
        let limit = u64::from(limit);
        assert_eq!(answer(SYSCALL, libc::SYS_setrlimit, [limit, 1, 0]), refused);
        assert_eq!(answer(SYSCALL, libc::SYS_setrlimit, [HIGH | limit, 1, 0]), refused);
        assert_eq!(answer(SYSCALL, libc::SYS_prlimit64, [0, limit, 1]), refused);
        assert_eq!(answer(SYSCALL, libc::SYS_prlimit64, [0, limit, HIGH]), refused);
        assert_eq!(answer(SYSCALL, libc::SYS_prlimit64, [0, limit, 0]), 0);
    }
    let sharing = [NO_FILE, u64::from(FICLONE), 0];
    assert_eq!(answer(SYSCALL, libc::SYS_ioctl, sharing), libc::EBADF);
    assert_eq!(answer(SYSCALL, libc::SYS_close, [NO_FILE, 0, 0]), libc::EBADF);
}

#[test]
fn a_command_in_a_copy_is_refused_the_calls_that_load_a_module() {
    if !cfg!(target_arch = "x86_64") || !alone("calls::a_command_in_a_copy_is_refused_the_calls_that_load_a_module") {
        return;
    }
    const FLAGS: u64 = (libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u64;
    let mut refused = Vec::new();
    for (words, error) in [
        ([40, 5, 0], EAFNOSUPPORT),
        ([38, 5, 0], EAFNOSUPPORT),
        ([17, 3, 0], EAFNOSUPPORT),
        ([HIGH | 38, HIGH | 5, 0], EAFNOSUPPORT),
        ([1, 1, 2], EPROTONOSUPPORT),
        ([2, 10, 0], EPROTONOSUPPORT),
        ([2, 5, 0], EPROTONOSUPPORT),
        ([2, 6, 0], EPROTONOSUPPORT),
        ([2, 3, 0], EPROTONOSUPPORT),
        ([2, 1, 17], EPROTONOSUPPORT),
        ([2, 1, 132], EPROTONOSUPPORT),
        ([2, 1, 262], EPROTONOSUPPORT),
        ([2, FLAGS | 2, 115], EPROTONOSUPPORT),
        ([HIGH | 2, HIGH | 1, HIGH | 132], EPROTONOSUPPORT),
        ([10, 2, 1], EPROTONOSUPPORT),
        ([10, 5, 132], EPROTONOSUPPORT),
        ([16, 3, 4], EPROTONOSUPPORT),
        ([16, 3, 6], EPROTONOSUPPORT),
        ([16, FLAGS | 3, 9], EPROTONOSUPPORT),
        ([16, 3, 12], EPROTONOSUPPORT),
        ([16, 3, 16], EPROTONOSUPPORT),
        ([HIGH | 16, HIGH | 3, HIGH | 16], EPROTONOSUPPORT),
    ] {
        refused.extend([libc::SYS_socket, libc::SYS_socketpair].map(|call| (call, words, error)));
    }
    let requests = BRIDGES.map(|request| (request, ENOPKG));
    for (request, error) in requests.into_iter().chain([(TIOCSETD, EINVAL)]) {
        for high in [0, HIGH] {
            refused.push((libc::SYS_ioctl, [NO_FILE, high | u64::from(request), 0], error));
        }
    }
    for option in TCP_LOADS.map(u64::from) {
        for high in [0, HIGH] {
            let words = [NO_FILE, high | u64::from(TCP), high | option];
            refused.push((libc::SYS_setsockopt, words, ENOPROTOOPT));
        }
    }
    let filter = filter::program().unwrap();
    for (call, [first, second, third], error) in &refused {
        let words = [*first, *second, *third, 0, 0, 0];
        let verdict = verdict(&filter, *call as u32, NATIVE, words);
        assert_eq!(verdict, libc::SECCOMP_RET_ERRNO | error, "{call} {words:x?}");
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let answer = |call, words| answer(&fixture, &id, SYSCALL, call, words);
    for (call, words, error) in refused {
        assert_eq!(answer(call, words), error.cast_signed(), "{call} {words:x?}");
    }

    for (family, kinds, protocols) in SOCKETS {
        for protocol in protocols
            .iter()
            .filter(|protocol| !matches!(protocol, 1 | 58) || family == 1)
        {
            let words = [family, kinds[0], *protocol].map(u64::from);
            assert_eq!(answer(libc::SYS_socket, words), 256 - 3, "{words:?}");
            let words = [HIGH | words[0], HIGH | FLAGS | words[1], HIGH | words[2]];
            assert_eq!(answer(libc::SYS_socket, words), 256 - 3, "{words:x?}");
            assert_eq!(answer(libc::SYS_socketpair, words), libc::EFAULT, "{words:x?}");
        }
    }
    for (call, words) in [
        (libc::SYS_ioctl, [NO_FILE, 0x5424, 0]),
        (libc::SYS_setsockopt, [NO_FILE, 6, 1]),
        (libc::SYS_setsockopt, [NO_FILE, 1, 31]),
    ] {
        assert_eq!(answer(call, words), libc::EBADF, "{call} {words:x?}");
    }
}

fn verdict(program: &[u8], call: u32, architecture: u32, words: [u64; 6]) -> u32 {
    let mut data = [call.to_le_bytes(), architecture.to_le_bytes(), [0; 4], [0; 4]].concat();
    data.extend(words.into_iter().flat_map(u64::to_le_bytes));
    let (mut at, mut held) = (0, 0);
    loop {
        let [a, b, met, unmet, c, d, e, f] = program[at * 8..][..8] else {
            panic!("the filter runs past its end");
        };
        let value = u32::from_le_bytes([c, d, e, f]);
        let skip = |holds: bool| usize::from(if holds { met } else { unmet });
        at += 1 + match u16::from_le_bytes([a, b]) {
            0x20 => {
                let from = value as usize;
                held = u32::from_le_bytes(data[from..from + 4].try_into().unwrap());
                0
            }
            0x54 => {
                held &= value;
                0
            }
            0x15 => skip(held == value),
            0x35 => skip(held >= value),
            0x06 => return value,
            other => panic!("{other:x} is no step of the filter"),
        };
    }
}

fn expected(call: u32, architecture: u32, words: [u64; 6]) -> u32 {
    let refused = [
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_io_uring_setup,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
    ];
    let (first, second) = (words[0] as u32, words[1] as u32);
    let third = words[2] as u32;
    let known = SOCKETS.iter().filter(|(family, ..)| *family == first);
    let made =
        |(_, kinds, protocols): &(u32, &[u32], &[u32])| kinds.contains(&(second & 15)) && protocols.contains(&third);
    let is = |known: libc::c_long| libc::c_long::from(call) == known;
    if architecture != NATIVE || call >= X32 || refused.into_iter().any(is) {
        libc::SECCOMP_RET_ERRNO | EPERM
    } else if is(libc::SYS_setrlimit) && first == libc::RLIMIT_CORE
        || is(libc::SYS_prlimit64) && second == libc::RLIMIT_CORE && words[2] != 0
    {
        libc::SECCOMP_RET_ERRNO | EINVAL
    } else if is(libc::SYS_socket) || is(libc::SYS_socketpair) {
        match (known.clone().count(), known.clone().any(made)) {
            (0, _) => libc::SECCOMP_RET_ERRNO | EAFNOSUPPORT,
            (_, false) => libc::SECCOMP_RET_ERRNO | EPROTONOSUPPORT,
            (_, true) => libc::SECCOMP_RET_ALLOW,
        }
    } else if is(libc::SYS_setsockopt) && second == TCP && TCP_LOADS.contains(&third) {
        libc::SECCOMP_RET_ERRNO | ENOPROTOOPT
    } else if is(libc::SYS_ioctl) && second == TIOCSETD {
        libc::SECCOMP_RET_ERRNO | EINVAL
    } else if is(libc::SYS_ioctl) && BRIDGES.contains(&second) {
        libc::SECCOMP_RET_ERRNO | ENOPKG
    } else if is(libc::SYS_ioctl) && second >> 8 & 0xff == 0x94 && ![9, 13, 54].contains(&(second & 0xff)) {
        libc::SECCOMP_RET_ERRNO | EPERM
    } else {
        libc::SECCOMP_RET_ALLOW
    }
}

fn word(low: impl Strategy<Value = u32>) -> impl Strategy<Value = u64> {
    let high = prop_oneof![3 => Just(0), 1 => Just(1), 1 => any::<u32>()];
    (low, high).prop_map(|(low, high)| u64::from(high) << 32 | u64::from(low))
}

fn one_of(values: &[u32]) -> impl Strategy<Value = u32> + use<> {
    prop::sample::select(values.to_vec())
}

fn arguments() -> impl Strategy<Value = [u64; 3]> {
    let kind = (0_u32..16, one_of(&[0, 0x800, 0x8_0000, 0x8_0800])).prop_map(|(kind, flags)| kind | flags);
    let socket = (
        word(prop_oneof![4 => one_of(&[1, 2, 10, 16]), 1 => 0_u32..50]),
        word(prop_oneof![2 => one_of(&[1, 2, 3, 5]), 1 => kind]),
        word(prop_oneof![4 => one_of(&[0, 1, 6, 17, 58]), 1 => 0_u32..300]),
    );
    let request = (
        word(any::<u32>()),
        word(prop_oneof![
            one_of(&BRIDGES),
            one_of(&[TIOCSETD, FICLONE, TCP]),
            0x9400_u32..0x9500,
            0x8940_u32..0x89b0,
            0_u32..16
        ]),
        word(prop_oneof![1 => one_of(&TCP_LOADS), 1 => 0_u32..50]),
    );
    prop_oneof![
        socket.prop_map(<[u64; 3]>::from),
        request.prop_map(<[u64; 3]>::from),
        any::<[u64; 3]>(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16384))]
    #[test]
    fn the_filter_refuses_what_it_names_and_nothing_else(
        call in prop_oneof![
            2 => 0_u32..512, 2 => Just(libc::SYS_ioctl as u32), 2 => Just(libc::SYS_setsockopt as u32),
            4 => prop::sample::select(vec![libc::SYS_socket as u32, libc::SYS_socketpair as u32]),
            2 => prop::sample::select(vec![libc::SYS_setrlimit as u32, libc::SYS_prlimit64 as u32]),
            1 => X32..X32 + 512, 1 => any::<u32>(),
        ],
        architecture in prop_oneof![8 => Just(NATIVE), 1 => Just(0x4000_0003), 1 => any::<u32>()],
        [first, second, third] in arguments(),
        rest in any::<[u64; 3]>(),
    ) {
        prop_assume!(cfg!(target_arch = "x86_64"));
        let words = [first, second, third, rest[0], rest[1], rest[2]];
        let program = filter::program().unwrap();
        prop_assert_eq!(verdict(&program, call, architecture, words), expected(call, architecture, words));
    }
}

#[test]
fn bubblewrap_runs_nothing_when_the_end_of_the_filter_never_comes() {
    if !cfg!(target_arch = "x86_64") || !alone("calls::bubblewrap_runs_nothing_when_the_end_of_the_filter_never_comes")
    {
        return;
    }
    let whole = filter::program().unwrap();
    for (given, runs) in [(&whole[..], true), (&whole[..whole.len() - HELD_BACK], false)] {
        let mut child = isolation::bwrap()
            .args(["--unshare-user", "--ro-bind", "/", "/", "--seccomp", "0", "echo", "ran"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(given).unwrap();
        let ended = child.wait_with_output().unwrap();
        assert_eq!((ended.status.success(), ended.stdout == b"ran\n"), (runs, runs));
        if !runs {
            assert!(
                String::from_utf8(ended.stderr)
                    .unwrap()
                    .contains("Invalid seccomp data")
            );
        }
    }
}
