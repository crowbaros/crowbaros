// SPDX-License-Identifier: MIT
//! Base's runit services as OS actions (`services list`, `services show`,
//! `services start`, `services stop`, `services restart`; ADR 0049, ADR 0054).
//!
//! `list` and `show` read what Base publishes for Monitor: root's
//! `crowbar-monitor-status` service writes `sv status` of every enabled
//! service to `/run/crowbar-monitor/services` every five seconds, so the
//! person reads each service's state with no root, no ask, and no access to
//! runit's private control files. A report older than 20 seconds is refused
//! as stale.
//!
//! `start`, `stop`, and `restart` go to Base's root helper, which runs `sv`
//! only on the person's yes at Fulcrum's ask. For a service Base keeps up
//! ([`crowbar_ipc::root_helper::KEPT_UP_SERVICES`]), `stop` and `restart` are
//! refused with the reason before anything is sent, and the root helper
//! refuses them again on its own; `start` may bring one that is down back.

use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::root_helper::{
    OutputStream, SERVICE_DIR, is_valid_service_name, kept_up_service, service_act_refusal,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where Base publishes `sv status` of every enabled service.
pub const DEFAULT_REPORT_PATH: &str = "/run/crowbar-monitor/services";

/// Optional environment variable overriding [`DEFAULT_REPORT_PATH`] (for tests).
pub const ENV_REPORT_PATH: &str = "CROWBAR_SERVICES_REPORT";

/// A report older than this is refused: Base refreshes it every five seconds.
pub const MAX_REPORT_AGE: Duration = Duration::from_secs(20);

/// Base's publisher writes at most 64 KiB; anything longer is not its report.
const MAX_REPORT_BYTES: u64 = 64 * 1024;

/// The report's path: [`ENV_REPORT_PATH`] when set and non-empty, otherwise
/// [`DEFAULT_REPORT_PATH`].
pub fn report_path() -> PathBuf {
    match std::env::var_os(ENV_REPORT_PATH) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(DEFAULT_REPORT_PATH),
    }
}

/// Empty arguments object for `services list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServicesListArgs {}

/// Arguments for `services show`, `start`, `stop`, and `restart`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceNameArgs {
    pub name: String,
}

/// What runit says a service is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    /// Running.
    Run,
    /// Not running.
    Down,
    /// Its `finish` script is running, after it stopped.
    Finish,
    /// runit could not say: the line holds why.
    Unknown,
}

impl ServiceState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Down => "down",
            Self::Finish => "finish",
            Self::Unknown => "unknown",
        }
    }
}

/// One enabled runit service, as Base's report gives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// Its name, the directory in `/var/service`.
    pub name: String,
    pub state: ServiceState,
    /// Its process, while it runs.
    pub pid: Option<u32>,
    /// How long it has been in this state.
    pub seconds: Option<u64>,
    /// Whether runit starts it at boot (no `down` file), or `None` when the
    /// report does not say, as for an unknown state.
    pub normally_up: Option<bool>,
    /// Whether it is paused (`sv pause`).
    pub paused: bool,
    /// Whether runit has been told to bring it up or down and it has not yet.
    pub want: Option<String>,
    /// When Base keeps it up, what it is: `services stop` and `services
    /// restart` refuse it, and `services start` may bring it back.
    pub kept_up: Option<String>,
    /// For an unknown state, what runit said.
    pub detail: Option<String>,
}

/// Every enabled service, and how old the report is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceList {
    pub services: Vec<Service>,
    pub report_age_secs: u64,
}

/// One of the three acts on a service, each carried out as root behind the ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServiceAct {
    Start,
    Stop,
    Restart,
}

impl ServiceAct {
    /// The act's word in its action name: `services start`, and so on.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
}

/// Answer after `sv` brought the service to its new state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceActResult {
    pub action: String,
    pub service: String,
    pub exit_code: i32,
}

/// Lists every enabled service from Base's report.
pub fn list() -> Result<ServiceList, ActionError> {
    list_from(&report_path())
}

/// Lists every enabled service from the report at `path`.
pub fn list_from(path: &Path) -> Result<ServiceList, ActionError> {
    let (text, age) = read_report(path)?;
    let services = parse_report(&text);
    if services.is_empty() {
        return Err(ActionError::unavailable(
            "Base's service report names no service; waiting for it to refresh.",
        ));
    }
    Ok(ServiceList {
        services,
        report_age_secs: age.as_secs(),
    })
}

/// One enabled service's state, from Base's report.
pub fn show(name: &str) -> Result<Service, ActionError> {
    show_from(&report_path(), name)
}

/// One enabled service's state, from the report at `path`.
pub fn show_from(path: &Path, name: &str) -> Result<Service, ActionError> {
    if !is_listable_name(name) {
        return Err(ActionError::invalid_input(format!(
            "Invalid service name '{}'.",
            name.escape_default()
        )));
    }
    list_from(path)?
        .services
        .into_iter()
        .find(|service| service.name == name)
        .ok_or_else(|| ActionError::invalid_input(format!("No service named '{name}' is enabled in {SERVICE_DIR}.")))
}

/// Why `act` on `name` is refused before any ask, or `None` when it may go
/// to the root helper. Monitor shows this beside a control it holds back.
pub fn refusal(act: ServiceAct, name: &str) -> Option<String> {
    service_act_refusal(act.name(), name)
}

/// Starts, stops, or restarts `name` through Base's root helper, behind
/// Fulcrum's ask.
pub fn run_act(act: ServiceAct, name: &str) -> Result<ServiceActResult, ActionError> {
    run_act_at(&root_helper::default_socket_path(), act, name, |_, _| {})
}

/// Same as [`run_act`] targeting an explicit root helper socket path, with
/// what `sv` prints passed to `on_output` as it comes.
pub fn run_act_at(
    socket: &Path,
    act: ServiceAct,
    name: &str,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<ServiceActResult, ActionError> {
    check_name(name)?;
    if let Some(reason) = refusal(act, name) {
        return Err(ActionError::permission_denied(reason));
    }
    let value = root_helper::run_action_streaming(socket, "services", act.name(), json!({ "name": name }), on_output)?;
    serde_json::from_value(value).map_err(|e| {
        ActionError::corrupt_state(format!(
            "Unreadable services {} result from root helper: {e}",
            act.name()
        ))
    })
}

/// Whether `name` is one runit may have in `/var/service` and `services list`
/// may show: 1 to 255 bytes, no `/` or control character, and not starting
/// with a dot, which runit passes over. Reading compares names and runs
/// nothing, so it takes every service Base reports; start, stop, and restart
/// take only names [`can_change`] allows.
pub fn is_listable_name(name: &str) -> bool {
    (1..=255).contains(&name.len()) && !name.starts_with('.') && !name.chars().any(|c| c == '/' || c.is_control())
}

/// Whether `start`, `stop`, and `restart` take `name` at all: the root
/// helper's own rule, [`is_valid_service_name`].
pub fn can_change(name: &str) -> bool {
    is_valid_service_name(name)
}

fn check_name(name: &str) -> Result<(), ActionError> {
    if is_valid_service_name(name) {
        Ok(())
    } else {
        Err(ActionError::invalid_input(format!(
            "Invalid service name '{}': use 1 to 64 letters, digits, dots, hyphens, underscores, or '@', starting with any of them but a dot or a hyphen.",
            name.escape_default()
        )))
    }
}

fn read_report(path: &Path) -> Result<(String, Duration), ActionError> {
    let unavailable = |e: std::io::Error| {
        ActionError::unavailable(format!(
            "Base's service report at {} is unavailable: {e}",
            path.display()
        ))
    };
    let file = std::fs::File::open(path).map_err(unavailable)?;
    let meta = file.metadata().map_err(unavailable)?;
    if !meta.is_file() {
        return Err(ActionError::unavailable(format!(
            "Base's service report at {} is not a file.",
            path.display()
        )));
    }
    // A clock set back reads as a fresh report rather than a stale one.
    let age = meta
        .modified()
        .map_err(unavailable)?
        .elapsed()
        .unwrap_or(Duration::ZERO);
    if age > MAX_REPORT_AGE {
        return Err(ActionError::unavailable(format!(
            "Base's service report is stale ({} seconds old); waiting for it to refresh.",
            age.as_secs()
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    if bytes.len() as u64 > MAX_REPORT_BYTES {
        return Err(ActionError::corrupt_state(
            "Base's service report is longer than 64 KiB.",
        ));
    }
    Ok((String::from_utf8_lossy(&bytes).into_owned(), age))
}

/// Reads `sv status` lines, as Base's publisher writes them, into services:
/// `run: /var/service/sshd: (pid 812) 3600s; run: log: (pid 811) 3600s`,
/// `down: /var/service/x: 5s, normally up, want up`, or
/// `fail: /var/service/x: unable to change to service directory: ...`. What a
/// service's log service is doing is left out. A line that names no service
/// in `/var/service` is passed over, and so is a last line with no newline,
/// which Base's publisher cut at its size limit.
pub fn parse_report(text: &str) -> Vec<Service> {
    let mut services: Vec<Service> = Vec::new();
    let whole = match text.rfind('\n') {
        Some(end) => &text[..end],
        None => "",
    };
    for line in whole.lines() {
        let Some(service) = parse_line(line) else {
            continue;
        };
        if !services.iter().any(|s| s.name == service.name) {
            services.push(service);
        }
    }
    services.sort_by(|a, b| a.name.cmp(&b.name));
    services
}

fn parse_line(line: &str) -> Option<Service> {
    let (word, rest) = line.split_once(": ")?;
    // A name may hold ": " itself, so on a status line the path ends at the
    // ": " that comes before `(pid N)` or the seconds in the state.
    let status_at = matches!(word, "run" | "down" | "finish")
        .then(|| {
            rest.match_indices(": ").map(|(at, _)| at).find(|&at| {
                let after = &rest[at + 2..];
                after.starts_with("(pid ") || after.starts_with(|c: char| c.is_ascii_digit())
            })
        })
        .flatten()
        .or_else(|| rest.find(": "));
    let (path, rest) = match status_at {
        Some(at) => (&rest[..at], &rest[at + 2..]),
        None => (rest.strip_suffix(':').unwrap_or(rest), ""),
    };
    // A service in Base's directory; never another path.
    let name = path.strip_prefix(SERVICE_DIR)?.strip_prefix('/')?;
    if !is_listable_name(name) {
        return None;
    }
    let kept_up = kept_up_service(name).map(str::to_string);
    let state = match word {
        "run" => ServiceState::Run,
        "down" => ServiceState::Down,
        "finish" => ServiceState::Finish,
        _ => {
            return Some(Service {
                name: name.to_string(),
                state: ServiceState::Unknown,
                pid: None,
                seconds: None,
                normally_up: None,
                paused: false,
                want: None,
                kept_up,
                detail: Some(format!("{word}: {}", rest.trim())),
            });
        }
    };
    // Only the service's own part: its log service follows after "; ".
    let own = rest.split("; ").next().unwrap_or("");
    let (pid, after_pid) = match own.strip_prefix("(pid ") {
        Some(tail) => {
            let (pid, tail) = tail.split_once(") ")?;
            (pid.parse::<u32>().ok(), tail)
        }
        None => (None, own),
    };
    let mut parts = after_pid.split(", ");
    let seconds = parts
        .next()
        .and_then(|s| s.strip_suffix('s'))
        .and_then(|s| s.parse::<u64>().ok());
    // `sv` says "normally down" of a running service, and "normally up" of
    // one that is not, only when that differs from what it is now.
    let mut normally_up = pid.is_some();
    let mut paused = false;
    let mut want = None;
    for flag in parts {
        match flag.trim() {
            "normally up" => normally_up = true,
            "normally down" => normally_up = false,
            "paused" => paused = true,
            "want up" => want = Some("up".to_string()),
            "want down" => want = Some("down".to_string()),
            _ => {}
        }
    }
    Some(Service {
        name: name.to_string(),
        state,
        pid,
        seconds,
        normally_up: Some(normally_up),
        paused,
        want,
        kept_up,
        detail: None,
    })
}

/// How long, in a few characters: `42s`, `5m`, `3h 20m`, `2d 4h`.
pub fn format_duration(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// A service's state in a few words: `running 3h 20m`, `down 5s`, or what
/// runit said.
pub fn describe_state(service: &Service) -> String {
    let mut text = match service.state {
        ServiceState::Run => "running".to_string(),
        ServiceState::Down => "down".to_string(),
        ServiceState::Finish => "finishing".to_string(),
        ServiceState::Unknown => {
            return service.detail.clone().unwrap_or_else(|| "unknown".to_string());
        }
    };
    if let Some(seconds) = service.seconds {
        text.push(' ');
        text.push_str(&format_duration(seconds));
    }
    if service.paused {
        text.push_str(", paused");
    }
    match (service.state, service.normally_up) {
        (ServiceState::Run, Some(false)) => text.push_str(", normally down"),
        (ServiceState::Down | ServiceState::Finish, Some(true)) => text.push_str(", normally up"),
        _ => {}
    }
    if let Some(want) = &service.want {
        text.push_str(&format!(", want {want}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootReply, RootRequest};
    use std::fs::File;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Instant, SystemTime};

    const REPORT: &str = "\
run: /var/service/crowbar-compositor: (pid 702) 3725s
run: /var/service/crowbar-pipewire: (pid 1211) 50s, normally down
down: /var/service/sshd: 12s, normally up, want up
run: /var/service/socklog-unix: (pid 640) 90061s; run: log: (pid 639) 90061s
finish: /var/service/dhcpcd: (pid 77) 1s
down: /var/service/agetty-tty3: 4s
run: /var/service/iwd: (pid 900) 30s, paused
fail: /var/service/broken: unable to change to service directory: file does not exist
warning: /var/service/odd: unable to open supervise/ok: file does not exist
timeout 3 got cut here
run: /var/service/../etc: (pid 1) 1s
";

    struct Temp(PathBuf);

    impl Temp {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("cb-services-{}-{label}-{id}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn by_name<'a>(services: &'a [Service], name: &str) -> &'a Service {
        services.iter().find(|s| s.name == name).unwrap()
    }

    #[test]
    fn the_report_reads_each_services_state_and_leaves_its_log_out() {
        let services = parse_report(REPORT);
        let names: Vec<&str> = services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "agetty-tty3",
                "broken",
                "crowbar-compositor",
                "crowbar-pipewire",
                "dhcpcd",
                "iwd",
                "odd",
                "socklog-unix",
                "sshd"
            ]
        );
        let compositor = by_name(&services, "crowbar-compositor");
        assert_eq!(compositor.state, ServiceState::Run);
        assert_eq!(compositor.pid, Some(702));
        assert_eq!(compositor.seconds, Some(3725));
        assert_eq!(compositor.normally_up, Some(true));
        assert!(compositor.kept_up.as_deref().unwrap().contains("Fulcrum"));
        assert_eq!(describe_state(compositor), "running 1h 2m");

        let pipewire = by_name(&services, "crowbar-pipewire");
        assert_eq!(pipewire.normally_up, Some(false));
        assert_eq!(pipewire.kept_up, None);
        assert_eq!(describe_state(pipewire), "running 50s, normally down");

        let sshd = by_name(&services, "sshd");
        assert_eq!(sshd.state, ServiceState::Down);
        assert_eq!(sshd.pid, None);
        assert_eq!(sshd.normally_up, Some(true));
        assert_eq!(sshd.want.as_deref(), Some("up"));
        assert_eq!(describe_state(sshd), "down 12s, normally up, want up");

        let tty = by_name(&services, "agetty-tty3");
        assert_eq!(tty.normally_up, Some(false));
        assert_eq!(describe_state(tty), "down 4s");

        let socklog = by_name(&services, "socklog-unix");
        assert_eq!((socklog.pid, socklog.seconds), (Some(640), Some(90061)));
        assert_eq!(describe_state(socklog), "running 1d 1h");

        assert_eq!(by_name(&services, "dhcpcd").state, ServiceState::Finish);
        assert!(by_name(&services, "iwd").paused);

        let broken = by_name(&services, "broken");
        assert_eq!(broken.state, ServiceState::Unknown);
        assert_eq!(broken.normally_up, None);
        assert!(describe_state(broken).starts_with("fail: unable to change"));
        assert_eq!(by_name(&services, "odd").state, ServiceState::Unknown);
    }

    #[test]
    fn a_line_outside_var_service_and_a_last_line_cut_short_are_passed_over() {
        let services = parse_report(
            "run: /var/service/sshd: (pid 9) 5s\n\
             run: sshd-bare: (pid 3) 1s\n\
             error: stray: words from sv's stderr\n\
             run: /etc/sv/dbus: (pid 4) 1s\n\
             run: /var/service/_worker: (pid 5) 2s\n\
             run: /var/service/ssh",
        );
        let names: Vec<&str> = services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["_worker", "sshd"]);
        // Every name runit shows is listed, though only some may be changed.
        let odd = parse_report("run: /var/service/worker+metrics: (pid 6) 3s\n");
        assert_eq!(odd[0].name, "worker+metrics");
        assert!(!is_valid_service_name("worker+metrics"));
        assert!(!is_listable_name(".hidden") && !is_listable_name("a/b") && !is_listable_name("a\nb"));
        assert!(parse_report("run: /var/service/sshd: (pid 9) 5s").is_empty());
        // A name holding ": " is read whole.
        let colon = parse_report("run: /var/service/worker: metrics: (pid 7) 4s\ndown: /var/service/a: b: 2s\n");
        let names: Vec<&str> = colon.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a: b", "worker: metrics"]);
        assert_eq!((colon[1].pid, colon[1].seconds), (Some(7), Some(4)));
        assert_eq!(colon[0].seconds, Some(2));
    }

    #[test]
    fn show_takes_every_name_list_shows() {
        let report = Temp::new("odd-names");
        std::fs::write(
            &report.0,
            "run: /var/service/worker+metrics: (pid 6) 3s\nrun: /var/service/worker: metrics: (pid 7) 4s\n",
        )
        .unwrap();
        for name in ["worker+metrics", "worker: metrics"] {
            assert_eq!(show_from(&report.0, name).unwrap().name, name);
        }
        let schema = crate::describe::descriptor_for(crate::ActionId::ServicesShow).input_schema;
        assert!(schema["properties"]["name"].get("pattern").is_none(), "{schema}");
        assert_eq!(schema["properties"]["name"]["maxLength"], 255);
    }

    #[test]
    fn list_and_show_read_a_fresh_report_and_refuse_a_stale_empty_or_missing_one() {
        let report = Temp::new("report");
        let err = list_from(&report.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);

        std::fs::write(&report.0, REPORT).unwrap();
        let list = list_from(&report.0).unwrap();
        assert_eq!(list.services.len(), 9);
        assert!(list.report_age_secs <= 2);
        let shown = show_from(&report.0, "sshd").unwrap();
        assert_eq!(shown.state, ServiceState::Down);
        assert_eq!(
            show_from(&report.0, "no-such-service").unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(
            show_from(&report.0, "../sshd").unwrap_err().kind,
            ErrorKind::InvalidInput
        );

        File::options()
            .write(true)
            .open(&report.0)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(30))
            .unwrap();
        let err = list_from(&report.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("stale"), "{}", err.message);

        std::fs::write(&report.0, "").unwrap();
        assert_eq!(list_from(&report.0).unwrap_err().kind, ErrorKind::Unavailable);

        std::fs::write(&report.0, "x".repeat(64 * 1024 + 1)).unwrap();
        assert_eq!(list_from(&report.0).unwrap_err().kind, ErrorKind::CorruptState);
    }

    fn answer_once(socket: &Path, reply: RootReply) -> std::thread::JoinHandle<RootRequest> {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            framed.write_frame_before(&RootReply::Running, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "ok: run: /var/service/sshd: (pid 9) 0s\n".into(),
                    },
                    deadline,
                )
                .unwrap();
            framed.write_frame_before(&reply, deadline).unwrap();
            req
        })
    }

    #[test]
    fn each_act_goes_to_the_root_helper_by_name_and_reads_its_answer() {
        for act in [ServiceAct::Start, ServiceAct::Stop, ServiceAct::Restart] {
            let socket = Temp::new(act.name());
            let server = answer_once(
                &socket.0,
                RootReply::Ok {
                    result: json!({ "action": act.name(), "service": "sshd", "exit_code": 0 }),
                },
            );
            let mut printed = String::new();
            let result = run_act_at(&socket.0, act, "sshd", |_, text| printed.push_str(text)).unwrap();
            assert_eq!(
                result,
                ServiceActResult {
                    action: act.name().into(),
                    service: "sshd".into(),
                    exit_code: 0
                }
            );
            assert!(printed.starts_with("ok: run:"), "{printed}");
            assert_eq!(
                server.join().unwrap(),
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "services".into(),
                        act: act.name().into(),
                        args: json!({ "name": "sshd" }),
                    },
                    thread_id: crate::root_helper::thread_id_from_env(),
                }
            );
        }
    }

    #[test]
    fn a_kept_up_stop_or_restart_and_a_bad_name_are_refused_before_the_root_helper_is_asked() {
        // Nothing listens here: a call that reached for the root helper would
        // be `unavailable`, not refused.
        let missing = Temp::new("never-asked");
        for act in [ServiceAct::Stop, ServiceAct::Restart] {
            let err = run_act_at(&missing.0, act, "crowbar-lever", |_, _| {}).unwrap_err();
            assert_eq!(err.kind, ErrorKind::PermissionDenied);
            assert!(err.message.contains("Base keeps 'crowbar-lever' up"), "{}", err.message);
            assert!(refusal(act, "crowbar-compositor").is_some());
            assert!(refusal(act, "crowbar-pipewire").is_none());
        }
        assert!(refusal(ServiceAct::Start, "crowbar-lever").is_none());
        assert_eq!(
            run_act_at(&missing.0, ServiceAct::Start, "crowbar-lever", |_, _| {})
                .unwrap_err()
                .kind,
            ErrorKind::Unavailable
        );
        for bad in ["", "../sshd", "/var/service/sshd", "-r", "a b"] {
            let err = run_act_at(&missing.0, ServiceAct::Start, bad, |_, _| {}).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn durations_read_in_a_few_characters() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(59), "59s");
        assert_eq!(format_duration(60), "1m");
        assert_eq!(format_duration(3600), "1h");
        assert_eq!(format_duration(3660), "1h 1m");
        assert_eq!(format_duration(86_400), "1d");
        assert_eq!(format_duration(90_061), "1d 1h");
    }
}
