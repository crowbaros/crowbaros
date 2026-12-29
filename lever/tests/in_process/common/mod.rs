//! Shared fakes for the tests that run Lever's `Service` in the test process.

pub(crate) mod fake_harness;
#[path = "../../shared/fake_root_helper.rs"]
pub(crate) mod fake_root_helper;
#[path = "../../shared/four_kind_crowbar.rs"]
pub(crate) mod four_kind_crowbar;
#[path = "../../shared/full_socket.rs"]
pub(crate) mod full_socket;
#[path = "../../shared/sources.rs"]
mod sources;
#[path = "../../shared/temp_dir.rs"]
mod temp_dir;

use std::time::Duration;
pub(crate) use temp_dir::TempDir;

pub(crate) const LIMIT: Duration = Duration::from_secs(30);

/// The working directory Lever reads an instance's Models for when no
/// thread names another: the person's home.
pub(crate) fn home_dir() -> String {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty() && std::path::Path::new(h).is_absolute())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .and_then(|p| p.to_str().map(str::to_string))
        })
        .unwrap_or_else(|| "/".to_string())
}

#[test]
fn no_test_here_starts_a_process_of_its_own() {
    let starts_one = [
        concat!("process::", "Command"),
        concat!("process::", "Child"),
        concat!("process::", "{"),
        concat!("process::", "*"),
        concat!("Command::", "new("),
        concat!("CARGO_BIN_", "EXE"),
        concat!("fork", "("),
    ];
    let sources = sources::rust_sources(&["tests/in_process", "tests/shared"]);
    assert!(sources.len() >= 4, "found {} source files", sources.len());
    for (path, source) in sources {
        for start in starts_one {
            assert!(
                !source.contains(start),
                "{} has `{start}`: the service the tests here run in this program waits for every ended child of \
                 the program that it did not start, so a test here that starts a process and waits for it finds \
                 it already taken. A test that starts a process is one of tests/suite.",
                path.display(),
            );
        }
    }
}

pub(crate) fn mcp_request(
    service: &mut crowbar_lever::service::Service,
    log: &mut crowbar_lever::log::Log,
    request: &serde_json::Value,
) -> serde_json::Value {
    let peer = 824;
    let result = service.handle_request(peer, true, false, request, log);
    if let Some(message) = result.reply {
        return message;
    }
    mcp_reply(service, log, peer)
}

pub(crate) fn mcp_reply(
    service: &mut crowbar_lever::service::Service,
    log: &mut crowbar_lever::log::Log,
    peer: u64,
) -> serde_json::Value {
    let deadline = std::time::Instant::now() + LIMIT;
    while std::time::Instant::now() < deadline {
        if let Some(reply) = service
            .on_probe_ready(log)
            .replies
            .into_iter()
            .find(|r| r.peer_id == peer)
        {
            return reply.message;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("no reply to an MCP server request");
}
