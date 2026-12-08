//! The compositor opens every descriptor close-on-exec (ADR 0016), so that
//! nothing a process starts could inherit a connection, a listener, or the
//! seat. The compositor itself starts no process at all.
//!
//! This file holds one test, so that no other test's descriptors are open in
//! the process while it looks.

mod common;

use std::collections::BTreeSet;

use common::Compositor;

fn open_descriptors() -> BTreeSet<i32> {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().to_str()?.parse().ok())
        .collect()
}

#[test]
fn every_descriptor_the_compositor_opens_is_close_on_exec() {
    let before = open_descriptors();

    let compositor = Compositor::start();
    let _shell = compositor.shell();
    let mut client = compositor.app();
    client.roundtrip().unwrap();

    let opened: Vec<i32> = open_descriptors().difference(&before).copied().collect();
    // Event loop + waker, shell/apps/control sockets, and accepted connections.
    assert!(opened.len() >= 7, "only {} descriptors were opened", opened.len());
    for fd in opened {
        let Ok(fdinfo) = std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}")) else {
            // Closed since it was listed, such as the handle on the listing.
            continue;
        };
        let flags = fdinfo
            .lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .map(str::trim)
            .and_then(|octal| u64::from_str_radix(octal, 8).ok())
            .expect("fdinfo reports octal flags");
        let target = std::fs::read_link(format!("/proc/self/fd/{fd}")).unwrap_or_default();
        assert!(
            (flags & u64::from(rustix::fs::OFlags::CLOEXEC.bits())) != 0,
            "descriptor {fd} ({}) would be inherited by a child process",
            target.display()
        );
    }
}
