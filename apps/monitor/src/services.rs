// SPDX-License-Identifier: MIT
//! Base's services for Monitor's Services & Storage view, through the OS
//! actions (ADR 0049): Monitor reads them with `services list`, and starts,
//! stops, and restarts one with the same actions the person runs at a
//! terminal and the Agent calls. A change goes to Base's root helper and
//! waits for the person's yes at Fulcrum's ask; Monitor opens no terminal and
//! takes no password.

pub use crowbar_actions::services::{Service, ServiceAct, ServiceState, describe_state};
use crowbar_actions::{ActionError, ErrorKind};

/// Every enabled service, or why they cannot be read.
pub fn read() -> Result<Vec<Service>, String> {
    crowbar_actions::services::list()
        .map(|list| list.services)
        .map_err(|e| e.message)
}

/// Whether `act` makes sense for `service` now, and is not one Base refuses:
/// start one that is not running; stop one that runs, or that runit is still
/// trying to bring up (a service that keeps failing reads `down` or `finish`
/// and `want up` between tries); restart one that runs. Never stop or
/// restart one Base keeps up.
pub fn offered(service: &Service, act: ServiceAct) -> bool {
    let running = service.state == ServiceState::Run;
    let allowed = || crowbar_actions::services::refusal(act, &service.name).is_none();
    match act {
        ServiceAct::Start => !running,
        ServiceAct::Stop => {
            let retrying = service.want.as_deref() == Some("up") || service.state == ServiceState::Finish;
            (running || retrying) && allowed()
        }
        ServiceAct::Restart => running && allowed(),
    }
}

/// The service a click on `row` acts on: the one drawn in that row, as the
/// person saw it, and only while it is still listed and the act is still
/// offered. A list that changed between drawing and the click never turns a
/// click on one service into an act on its neighbour.
pub fn clicked<'a>(drawn: &[String], listed: &'a [Service], row: usize, act: ServiceAct) -> Option<&'a Service> {
    let name = drawn.get(row)?;
    listed
        .iter()
        .find(|service| &service.name == name)
        .filter(|service| offered(service, act))
}

/// The button's label for `act`.
pub const fn label(act: ServiceAct) -> &'static str {
    match act {
        ServiceAct::Start => "Start",
        ServiceAct::Stop => "Stop",
        ServiceAct::Restart => "Restart",
    }
}

/// What Monitor says while `act` on `name` waits for the person's yes.
pub fn waiting(act: ServiceAct, name: &str) -> String {
    format!("Waiting for your yes to {} {name}…", act.name())
}

/// Starts, stops, or restarts `name` behind the ask, and says how it went in
/// one line for Monitor's footer.
pub fn run(act: ServiceAct, name: &str) -> String {
    let mut last = String::new();
    let socket = crowbar_actions::root_helper::default_socket_path();
    let result = crowbar_actions::services::run_act_at(&socket, act, name, |_, text| {
        if let Some(line) = text.lines().rev().find(|line| !line.trim().is_empty()) {
            last = line.trim().to_string();
        }
    });
    outcome(act, name, result.map(|_| ()), &last)
}

/// How an act ended, in one line: what was done, a no at the ask, a refusal
/// with its reason, or what `sv` said when the service did not get there.
pub fn outcome(act: ServiceAct, name: &str, result: Result<(), ActionError>, sv_said: &str) -> String {
    let done = match act {
        ServiceAct::Start => "Started",
        ServiceAct::Stop => "Stopped",
        ServiceAct::Restart => "Restarted",
    };
    match result {
        Ok(()) => format!("{done} {name}. The list catches up within five seconds."),
        Err(e) if e.kind == ErrorKind::PermissionDenied && e.message.starts_with("Refused at Fulcrum's ask") => {
            format!("Cancelled. {name} was left as it was.")
        }
        Err(e) if e.kind == ErrorKind::IoError && !sv_said.is_empty() => {
            format!("Could not {} {name}: {}", act.name(), printable(sv_said))
        }
        Err(e) => format!("Could not {} {name}: {}", act.name(), printable(&e.message)),
    }
}

/// One line as the footer may show it: no control characters from `sv` or a
/// service's name.
fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(name: &str, state: ServiceState) -> Service {
        Service {
            name: name.into(),
            state,
            pid: (state == ServiceState::Run).then_some(42),
            seconds: Some(10),
            normally_up: Some(true),
            paused: false,
            want: None,
            kept_up: crowbar_ipc_kept_up(name),
            detail: None,
        }
    }

    fn crowbar_ipc_kept_up(name: &str) -> Option<String> {
        crowbar_actions::services::parse_report(&format!("run: /var/service/{name}: (pid 1) 1s\n"))
            .pop()
            .and_then(|s| s.kept_up)
    }

    #[test]
    fn a_running_service_offers_stop_and_restart_and_one_that_is_down_offers_start() {
        let running = service("crowbar-pipewire", ServiceState::Run);
        assert!(!offered(&running, ServiceAct::Start));
        assert!(offered(&running, ServiceAct::Stop));
        assert!(offered(&running, ServiceAct::Restart));
        for state in [ServiceState::Down, ServiceState::Unknown] {
            let down = service("sshd", state);
            assert!(offered(&down, ServiceAct::Start), "{state:?}");
            assert!(!offered(&down, ServiceAct::Stop), "{state:?}");
            assert!(!offered(&down, ServiceAct::Restart), "{state:?}");
        }
    }

    #[test]
    fn a_service_that_keeps_failing_offers_stop() {
        let mut flapping = service("sshd", ServiceState::Down);
        flapping.want = Some("up".into());
        assert!(offered(&flapping, ServiceAct::Stop));
        assert!(offered(&flapping, ServiceAct::Start));
        assert!(!offered(&flapping, ServiceAct::Restart));
        let finishing = service("sshd", ServiceState::Finish);
        assert!(offered(&finishing, ServiceAct::Stop));
        let mut lever = service("crowbar-lever", ServiceState::Down);
        lever.want = Some("up".into());
        assert!(!offered(&lever, ServiceAct::Stop));
    }

    #[test]
    fn a_click_acts_on_the_service_drawn_in_its_row() {
        let drawn: Vec<String> = ["crowbar-pipewire", "sshd"].map(String::from).to_vec();
        // A service appears above them after the list was drawn.
        let listed = vec![
            service("bluetoothd", ServiceState::Run),
            service("crowbar-pipewire", ServiceState::Run),
            service("sshd", ServiceState::Run),
        ];
        let target = clicked(&drawn, &listed, 1, ServiceAct::Stop).unwrap();
        assert_eq!(target.name, "sshd");
        // One that has gone, or whose act is no longer offered, is not acted on.
        assert!(clicked(&drawn, &listed[..2], 1, ServiceAct::Stop).is_none());
        assert!(clicked(&drawn, &listed, 1, ServiceAct::Start).is_none());
        assert!(clicked(&drawn, &listed, 5, ServiceAct::Stop).is_none());
    }

    #[test]
    fn a_service_base_keeps_up_offers_start_alone() {
        let lever = service("crowbar-lever", ServiceState::Run);
        assert!(lever.kept_up.is_some());
        assert!(!offered(&lever, ServiceAct::Stop));
        assert!(!offered(&lever, ServiceAct::Restart));
        let down = service("crowbar-lever", ServiceState::Down);
        assert!(offered(&down, ServiceAct::Start));
    }

    #[test]
    fn each_outcome_reads_as_one_plain_line() {
        assert_eq!(
            outcome(ServiceAct::Restart, "sshd", Ok(()), ""),
            "Restarted sshd. The list catches up within five seconds."
        );
        assert_eq!(
            outcome(
                ServiceAct::Stop,
                "sshd",
                Err(ActionError::permission_denied("Refused at Fulcrum's ask.")),
                ""
            ),
            "Cancelled. sshd was left as it was."
        );
        assert_eq!(
            outcome(
                ServiceAct::Start,
                "sshd",
                Err(ActionError::io("/usr/bin/sv exited with exit status: 1")),
                "timeout: down: /var/service/sshd: 1s, normally up, want up"
            ),
            "Could not start sshd: timeout: down: /var/service/sshd: 1s, normally up, want up"
        );
        assert_eq!(
            outcome(
                ServiceAct::Stop,
                "crowbar-lever",
                Err(ActionError::permission_denied("Base keeps 'crowbar-lever' up.")),
                ""
            ),
            "Could not stop crowbar-lever: Base keeps 'crowbar-lever' up."
        );
        assert_eq!(
            outcome(
                ServiceAct::Start,
                "sshd",
                Err(ActionError::unavailable("Could not confirm act\nwith Fulcrum")),
                ""
            ),
            "Could not start sshd: Could not confirm act with Fulcrum"
        );
        assert_eq!(waiting(ServiceAct::Stop, "sshd"), "Waiting for your yes to stop sshd…");
    }
}
