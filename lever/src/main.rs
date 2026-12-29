//! Lever (`crowbar-lever`): the CrowbarOS service that runs from boot as the
//! person, answers the shell on its surface socket and the person's clients on
//! its person socket, drives harnesses over ACP or Claude Code stream-json, and
//! keeps the record of every thread in the person's home.

use crowbar_lever::mcp;
use crowbar_lever::server::{
    self, DEFAULT_CGROUP_DIR, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Deadlines,
    DiscoveryWaits, Options,
};
use crowbar_lever::terminal_pipe;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "usage: crowbar-lever \
  --state <dir> \
  --surface-socket <path> --shell-uid <uid> \
  --person-socket <path> --person-uid <uid> \
  [--settings <path>] \
  [--fulcrum-wayland-socket <path>] \
  [--cgroup-dir <path>] [--services-report <path>] [--thread-files <dir>] \
  [--idle-timeout-ms <ms>] [--stop-timeout-ms <ms>] [--wake-quiet-ms <ms>] [--discovery-debounce-ms <ms>] [--discovery-timeout-ms <ms>] [--start-again-ms <ms>] \
  [--discovery-recheck-ms <ms>] [--export-foreground-ms <ms>] [--export-timeout-ms <ms>] [--export-retry-ms <ms>] \
  [--version-deadline-ms <ms>] [--stall-deadline-ms <ms>]";

fn parse_options(args: &[String]) -> Option<Options> {
    let mut state = None;
    let mut surface_socket = None;
    let mut shell_uid = None;
    let mut person_socket = None;
    let mut person_uid = None;
    let mut settings = None;
    let mut fulcrum_wayland_socket = None;
    let mut cgroup_dir = None;
    let mut services_report = None;
    let mut thread_files = None;
    let mut idle_timeout = None;
    let mut stop_timeout = None;
    let mut wake_quiet = None;
    let mut discovery_debounce = None;
    let mut discovery_recheck = None;
    let mut export_foreground = None;
    let mut export_timeout = None;
    let mut export_retry = None;
    let mut discovery_timeout = None;
    let mut start_again_after = None;
    let mut version_deadline = None;
    let mut stall_deadline = None;

    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let value = iter.next()?;
        if value.is_empty() {
            return None;
        }
        match flag.as_str() {
            "--state" if state.is_none() => state = Some(PathBuf::from(value)),
            "--surface-socket" if surface_socket.is_none() => surface_socket = Some(PathBuf::from(value)),
            "--shell-uid" if shell_uid.is_none() => shell_uid = Some(value.parse::<u32>().ok()?),
            "--person-socket" if person_socket.is_none() => person_socket = Some(PathBuf::from(value)),
            "--person-uid" if person_uid.is_none() => person_uid = Some(value.parse::<u32>().ok()?),
            "--settings" if settings.is_none() => settings = Some(PathBuf::from(value)),
            "--fulcrum-wayland-socket" if fulcrum_wayland_socket.is_none() => {
                fulcrum_wayland_socket = Some(PathBuf::from(value));
            }
            "--cgroup-dir" if cgroup_dir.is_none() => cgroup_dir = Some(PathBuf::from(value)),
            "--services-report" if services_report.is_none() => services_report = Some(PathBuf::from(value)),
            "--thread-files" if thread_files.is_none() => thread_files = Some(PathBuf::from(value)),
            "--stop-timeout-ms" if stop_timeout.is_none() => {
                stop_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--idle-timeout-ms" if idle_timeout.is_none() => {
                idle_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--wake-quiet-ms" if wake_quiet.is_none() => {
                wake_quiet = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--discovery-debounce-ms" if discovery_debounce.is_none() => {
                discovery_debounce = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--discovery-recheck-ms" if discovery_recheck.is_none() => {
                discovery_recheck = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--export-foreground-ms" if export_foreground.is_none() => {
                export_foreground = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--export-timeout-ms" if export_timeout.is_none() => {
                export_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--export-retry-ms" if export_retry.is_none() => {
                export_retry = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--discovery-timeout-ms" if discovery_timeout.is_none() => {
                discovery_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--start-again-ms" if start_again_after.is_none() => {
                start_again_after = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--version-deadline-ms" if version_deadline.is_none() => {
                version_deadline = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--stall-deadline-ms" if stall_deadline.is_none() => {
                stall_deadline = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            _ => return None,
        }
    }

    Some(Options {
        state: state?,
        surface_socket: surface_socket?,
        shell_uid: shell_uid?,
        person_socket: person_socket?,
        person_uid: person_uid?,
        settings,
        fulcrum_wayland_socket,
        cgroup_dir: cgroup_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_CGROUP_DIR)),
        services_report,
        thread_files,
        idle_timeout: idle_timeout.unwrap_or(DEFAULT_IDLE_TIMEOUT),
        stop_timeout: stop_timeout.unwrap_or(DEFAULT_STOP_TIMEOUT),
        wake_quiet: wake_quiet.unwrap_or(DEFAULT_WAKE_QUIET),
        discovery_waits: DiscoveryWaits {
            debounce: discovery_debounce.unwrap_or(DiscoveryWaits::DEFAULT.debounce),
            recheck: discovery_recheck.unwrap_or(DiscoveryWaits::DEFAULT.recheck),
            export_foreground: export_foreground.unwrap_or(DiscoveryWaits::DEFAULT.export_foreground),
            export_timeout: export_timeout.unwrap_or(DiscoveryWaits::DEFAULT.export_timeout),
            export_retry: export_retry.unwrap_or(DiscoveryWaits::DEFAULT.export_retry),
        },
        discovery_timeout,
        start_again_after,
        peer_deadlines: Deadlines {
            version: version_deadline.unwrap_or(Deadlines::DEFAULT.version),
            stall: stall_deadline.unwrap_or(Deadlines::DEFAULT.stall),
        },
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == [crowbar_lever::shared_mcp::RUN_SERVER] {
        if let Err(message) = crowbar_lever::shared_mcp::run() {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("mcp-bridge") && args.len() == 1 {
        if let Err(err) = mcp::run_stdio_bridge() {
            eprintln!("crowbar-lever mcp-bridge: {err}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("foot-pipe") {
        let Some(scope) = (args.len() == 2).then(|| args[1].as_str()) else {
            eprintln!("usage: crowbar-lever foot-pipe <visible|scrollback>");
            return ExitCode::from(2);
        };
        if let Err(err) = terminal_pipe::run_foot_pipe(scope) {
            eprintln!("crowbar-lever foot-pipe: {err}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    let Some(options) = parse_options(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if let Err(err) = server::run(options) {
        eprintln!("crowbar-lever: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_options_handles_settings_flag_and_rejects_harness_flags() {
        let base = |extra: &[&str]| -> Vec<String> {
            let mut args: Vec<String> = [
                "--state",
                "/tmp/s",
                "--surface-socket",
                "/tmp/surf",
                "--shell-uid",
                "1000",
                "--person-socket",
                "/tmp/pers",
                "--person-uid",
                "1001",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            args.extend(extra.iter().map(|s| (*s).to_string()));
            args
        };

        let default_opts = parse_options(&base(&[])).unwrap();
        assert_eq!(default_opts.settings, None);

        let custom = parse_options(&base(&["--settings", "/tmp/lever.json"])).unwrap();
        assert_eq!(custom.settings, Some(PathBuf::from("/tmp/lever.json")));
        assert!(parse_options(&base(&["--settings", "/tmp/a.json", "--settings", "/tmp/b.json"])).is_none());

        assert!(parse_options(&base(&["--harness", "/bin/agent"])).is_none());
        assert!(parse_options(&base(&["--harness-name", "OpenCode"])).is_none());
        assert!(parse_options(&base(&["--harness-dialect", "opencode-acp"])).is_none());
        assert!(parse_options(&base(&["--harness-arg", "acp"])).is_none());
        assert!(parse_options(&base(&["--harness-env", "FOO=1"])).is_none());
        assert!(parse_options(&base(&["--harness-watch", "/tmp/w"])).is_none());
    }

    #[test]
    fn parse_options_handles_cgroup_dir_flag() {
        let base = |extra: &[&str]| -> Vec<String> {
            let mut args: Vec<String> = [
                "--state",
                "/tmp/s",
                "--surface-socket",
                "/tmp/surf",
                "--shell-uid",
                "1000",
                "--person-socket",
                "/tmp/pers",
                "--person-uid",
                "1001",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            args.extend(extra.iter().map(|s| (*s).to_string()));
            args
        };

        let default_opts = parse_options(&base(&[])).unwrap();
        assert_eq!(default_opts.cgroup_dir, PathBuf::from(DEFAULT_CGROUP_DIR));

        let custom = parse_options(&base(&["--cgroup-dir", "/tmp/my-cg"])).unwrap();
        assert_eq!(custom.cgroup_dir, PathBuf::from("/tmp/my-cg"));

        assert!(parse_options(&base(&["--cgroup-dir", "/tmp/a", "--cgroup-dir", "/tmp/b"])).is_none());

        let wl = parse_options(&base(&[
            "--fulcrum-wayland-socket",
            "/run/crowbar-trusted/agent/wayland",
        ]))
        .unwrap();
        assert_eq!(
            wl.fulcrum_wayland_socket,
            Some(PathBuf::from("/run/crowbar-trusted/agent/wayland"))
        );
        assert!(
            parse_options(&base(&[
                "--fulcrum-wayland-socket",
                "/tmp/a",
                "--fulcrum-wayland-socket",
                "/tmp/b",
            ]))
            .is_none()
        );
    }

    #[test]
    fn each_wait_of_discovery_can_be_set_once_and_is_the_shipped_one_otherwise() {
        let parse = |extra: &[&str]| {
            let named = ["--state", "--surface-socket", "--person-socket"].map(|flag| [flag, "/tmp/x"]);
            let numbered = ["--shell-uid", "--person-uid"].map(|flag| [flag, "1000"]);
            let args: Vec<String> = [named.as_flattened(), numbered.as_flattened(), extra]
                .concat()
                .into_iter()
                .map(String::from)
                .collect();
            parse_options(&args).map(|options| {
                let DiscoveryWaits {
                    debounce,
                    recheck,
                    export_foreground,
                    export_timeout,
                    export_retry,
                } = options.discovery_waits;
                [debounce, recheck, export_foreground, export_timeout, export_retry].map(|wait| wait.as_millis())
            })
        };
        assert_eq!(parse(&[]), Some([400, 5000, 500, 15000, 5000]));
        let flags = [
            "--discovery-debounce-ms",
            "--discovery-recheck-ms",
            "--export-foreground-ms",
            "--export-timeout-ms",
            "--export-retry-ms",
        ];
        for (at, flag) in flags.into_iter().enumerate() {
            let mut expected = [400, 5000, 500, 15000, 5000];
            expected[at] = 7;
            assert_eq!(parse(&[flag, "7"]), Some(expected), "{flag}");
            assert_eq!(parse(&[flag, "7", flag, "8"]), None, "{flag}");
        }
    }
}
