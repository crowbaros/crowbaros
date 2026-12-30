use crowbar_protocol::lever::{DelegateStatus, StartFailure, TaskRetry, TurnFailure};
use std::borrow::Cow;

pub(crate) const SIGN_IN_UNKNOWN: &str = "Lever couldn’t check sign-in. Choose Check harnesses in Lever Settings.";
pub(crate) const TOOLS: &str = "The harness could not verify the folder, Model, effort and read-only tools. Check the instance settings. An update to the harness can also cause this.";
pub(crate) const ACCESS: &str =
    "Read-only access could not be verified. Check the child thread and the instance settings.";
pub(crate) const MODEL: &str = "The requested Model or effort is unavailable. Check the choices in Lever Settings.";
pub(crate) const SANDBOX: &str =
    "Command isolation could not be verified. Check the harness and sandbox tools before trying again.";
pub(crate) const START: &str = "Claude Code exited before the read-only session began. Check its sign-in and the sandbox tools before trying again.";
pub(crate) const CONFIG_FILE: &str =
    "Claude Code could not read its configuration file. Fix the file before trying again.";
pub(crate) const ORG_SETTINGS: &str = "Claude Code could not load your organization’s required settings. Check your connection or ask your administrator.";
pub(crate) const ORG_REFUSED: &str =
    "Claude Code’s request for your organization’s settings was refused. Sign in again or ask your administrator.";
pub(crate) const ORG_SIGN_IN: &str = "Your organization’s Claude Code sign-in ended. Sign in again in Lever Settings.";
pub(crate) const SETTINGS: &str = "The harness could not verify its settings. Check the instance in Lever Settings.";
pub(crate) const HOOKS: &str =
    "The harness could not confirm that hooks are off. Choose an instance without required hooks.";
pub(crate) const SERVERS: &str =
    "The harness could not confirm that tool servers are off. Check the instance configuration.";
pub(crate) const FEATURES: &str =
    "Codex could not confirm that everything a read-only session must not use is off. Check the instance settings.";
pub(crate) const VERSION: &str =
    "Lever cannot check a read-only session with this Codex version. Choose another harness or another Codex program.";
pub(crate) const STOPPED: &str = "Codex stopped before the read-only session could be checked. It may not know a setting Lever uses to limit it. Check the instance or choose another harness.";
pub(crate) const SUPPORT: &str =
    "This version of the harness cannot confirm read-only support. Choose another harness or another program.";
pub(crate) const RECORD: &str = "Antigravity’s own session record did not confirm read-only access, so no message was sent. An update to the CLI can cause this. Other Antigravity work is not affected.";
pub(crate) const CUSTOMIZED: &str = "Lever cannot confirm a read-only Antigravity session in this folder. It may have its own agent settings, such as an .agents folder, or be reached through a link.";
pub(crate) const TASK_TOOLS: &str =
    "The harness could not verify Lever’s task tools. Check the instance’s tool servers.";
pub(crate) const FOLDER_CHECK: &str =
    "Lever could not check the folder in time, so no message was sent. Try again shortly.";
pub(crate) const UNCHECKED: &str = "Lever could not check this task before its brief was sent. Nothing was sent.";
pub(crate) const UNAVAILABLE: &str =
    "The harness became unavailable before the task could start. Check it in Lever Settings.";
pub(crate) const INDEPENDENT: &str =
    "The thread became independent before the task could start. Send it a message to give it the work.";
pub(crate) const CHANGED: &str = "The session’s access changed. Check the child thread before starting another task.";
pub(crate) const HELPER: &str = "The session started a helper or other work of its own, which read-only access does not allow. Check the child thread before starting another task.";
pub(crate) const BACKGROUND: &str = "The session moved a command to the background, which read-only access does not allow. Check the child thread before starting another task.";
pub(crate) const UNSEEN_WORK: &str =
    "The session reported work that Lever did not see it start. Check the child thread before starting another task.";
pub(crate) const SETTINGS_CHANGED: &str =
    "The session’s settings changed while it was working. Check the child thread before starting another task.";
pub(crate) const TOOLS_CHANGED: &str = "The session’s tools or slash commands changed while it was working. Check the child thread before starting another task.";
pub(crate) const SERVERS_CHANGED: &str =
    "The session’s tool servers changed while it was working. Check the child thread before starting another task.";
pub(crate) const MODE_CHANGED: &str =
    "The session left its read-only mode. Check the child thread before starting another task.";

pub(crate) fn explanation<'a>(
    error: Option<&'a str>,
    ours: bool,
    failure: Option<&TurnFailure>,
    failed_start: Option<&TaskRetry>,
    checked_folder: bool,
    never_sent: bool,
) -> Cow<'a, str> {
    let failed_start = failed_start.filter(|_| never_sent);
    if let Some(retry) = failed_start.filter(|retry| retry.reason != StartFailure::Exited) {
        return retry.advice().into();
    }
    if let Some(known) = known(error, never_sent) {
        return known.into();
    }
    if let Some(retry) = failed_start {
        return retry.advice().into();
    }
    if let Some(reason) = error.filter(|_| ours) {
        return reason.into();
    }
    if let Some(reason) = failure.and_then(TurnFailure::reason) {
        return reason.into();
    }
    if checked_folder {
        "The cause is unknown. Open the child thread to check its work.".into()
    } else {
        "The task failed during setup. Open the child thread to check what happened.".into()
    }
}

pub(crate) fn for_the_parent(reason: &str) -> String {
    reason
        .replace("Open the child thread", "Ask the person to open the child thread")
        .replace("Check the child thread", "Ask the person to check the child thread")
}

fn known(error: Option<&str>, never_sent: bool) -> Option<&'static str> {
    if let Some(summary) = error.and_then(|message| message.lines().next())
        && let Some(advice) = [CONFIG_FILE, ORG_SETTINGS, ORG_REFUSED, ORG_SIGN_IN]
            .into_iter()
            .find(|&advice| advice == summary)
    {
        return Some(advice);
    }
    Some(match error {
        Some(TOOLS) => TOOLS,
        Some(ACCESS | "The live session does not match the requested read-only settings.") => ACCESS,
        Some(MODEL) => MODEL,
        Some(CHANGED) => CHANGED,
        Some(HELPER) => HELPER,
        Some(BACKGROUND) => BACKGROUND,
        Some(UNSEEN_WORK) => UNSEEN_WORK,
        Some(SETTINGS_CHANGED) => SETTINGS_CHANGED,
        Some(TOOLS_CHANGED) => TOOLS_CHANGED,
        Some(SERVERS_CHANGED) => SERVERS_CHANGED,
        Some(MODE_CHANGED) => MODE_CHANGED,
        Some(SETTINGS) => SETTINGS,
        Some(SANDBOX) => SANDBOX,
        Some(START) => START,
        Some(HOOKS) => HOOKS,
        Some(SERVERS) => SERVERS,
        Some(reason) if reason.starts_with(FEATURES) => FEATURES,
        Some(reason) if reason.starts_with(VERSION) => VERSION,
        Some(STOPPED) => STOPPED,
        Some(SUPPORT) => SUPPORT,
        Some(RECORD) => RECORD,
        Some(CUSTOMIZED) => CUSTOMIZED,
        Some(TASK_TOOLS) => TASK_TOOLS,
        Some(FOLDER_CHECK) => FOLDER_CHECK,
        Some(UNCHECKED) => UNCHECKED,
        Some(UNAVAILABLE) => UNAVAILABLE,
        Some(INDEPENDENT) => INDEPENDENT,
        Some("The harness exited unexpectedly.") if never_sent => return None,
        Some("The harness exited unexpectedly.") => {
            "The harness exited unexpectedly. Check the child thread before trying again."
        }
        Some(
            "The task’s folder changed before the message was sent."
            | "The read-only session is no longer in the checked folder."
            | "Could not check the read-only session’s folder."
            | "The task folder could not be checked.",
        ) => "The folder could not be verified. Check the project location before trying again.",
        Some(reason)
            if reason == DelegateStatus::DelegationOff.label()
                || reason == DelegateStatus::ProjectRestricted.label() =>
        {
            "Delegation is disabled for this task. Check the project and instance in Lever Settings."
        }
        Some(reason) if reason == DelegateStatus::NotSignedIn.label() => {
            "The harness needs a sign-in. Open Lever Settings to connect it."
        }
        Some(reason) if reason == DelegateStatus::SignInUnknown.label() => SIGN_IN_UNKNOWN,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{FailureCause, RetryState};

    fn explanation(error: Option<&str>, checked_folder: bool) -> Cow<'_, str> {
        super::explanation(error, false, None, None, checked_folder, false)
    }

    #[test]
    fn a_refused_start_has_the_same_advice_on_recovery_and_shares_no_private_details() {
        for advice in [CONFIG_FILE, ORG_SETTINGS, ORG_REFUSED, ORG_SIGN_IN] {
            let message = format!("{advice}\nPrivate detail");
            for (checked_folder, never_sent) in [(false, true), (false, false), (true, false)] {
                assert_eq!(
                    super::explanation(Some(&message), false, None, None, checked_folder, never_sent),
                    advice
                );
                for other in [format!("{advice} Private detail"), format!("Private detail\n{advice}")] {
                    assert_eq!(
                        explanation(Some(&other), checked_folder),
                        explanation(None, checked_folder)
                    );
                }
            }
        }
    }

    #[test]
    fn a_saved_cause_is_named_unless_our_own_reason_says_more() {
        let failed = |cause| TurnFailure {
            resets_at: None,
            cause,
            instance: Some("work".into()),
            harness: "Codex".into(),
            offers_sign_in: false,
        };
        for (cause, expected) in [
            (FailureCause::UsageLimit, "Codex has reached a usage limit."),
            (FailureCause::NotSignedIn, "Codex needs you to sign in."),
            (FailureCause::ModelUnavailable, "Codex cannot use this Model right now."),
            (
                FailureCause::Unreachable,
                "Codex could not reach its Model. Check your connection.",
            ),
            (
                FailureCause::HarnessMissing,
                "Codex could not start. Check that it is installed.",
            ),
            (FailureCause::HarnessStopped, "Codex stopped before it finished."),
        ] {
            let failure = failed(cause);
            for checked in [false, true] {
                let named = super::explanation(Some("Private detail"), false, Some(&failure), None, checked, false);
                assert_eq!(named, expected);
                assert_eq!(
                    super::explanation(Some(MODEL), true, Some(&failure), None, checked, false),
                    MODEL
                );
            }
        }
        let other = failed(FailureCause::Other("private-word".into()));
        assert!(super::explanation(None, false, Some(&other), None, true, false).contains("cause is unknown"));
        let exit = Some("The harness exited unexpectedly.");
        let stopped = failed(FailureCause::HarnessStopped);
        assert_eq!(
            super::explanation(exit, false, Some(&stopped), None, false, true),
            "Codex stopped before it finished."
        );
        assert!(super::explanation(exit, false, Some(&stopped), None, true, false).contains("Check the child thread"));
    }

    #[test]
    fn starts_that_ran_out_say_why_and_what_to_do_unless_a_cause_is_known() {
        for reason in StartFailure::KNOWN {
            let retry = TaskRetry {
                attempt: 3,
                limit: 3,
                reason: reason.clone(),
                state: RetryState::Unsent,
            };
            let said =
                |never_sent| super::explanation(Some("Private detail"), false, None, Some(&retry), false, never_sent);
            assert!(said(true).starts_with(retry.reason()), "{reason}");
            assert!(said(true).len() > retry.reason().len(), "{reason}");
            assert!(said(false).contains("failed during setup"), "{reason}");
            for ours in [START, TOOLS, FOLDER_CHECK] {
                let told = super::explanation(Some(ours), true, None, Some(&retry), false, true);
                assert_eq!(told == ours, *reason == StartFailure::Exited, "{reason} {told}");
            }
        }
    }

    #[test]
    fn the_parent_is_never_sent_to_a_thread_it_cannot_read() {
        let mut reasons: Vec<String> = [CHANGED, HELPER, ACCESS, MODE_CHANGED].map(str::to_owned).into();
        reasons.extend([false, true].map(|checked| explanation(None, checked).into_owned()));
        reasons.extend(StartFailure::KNOWN.iter().map(|reason| {
            let spent = TaskRetry {
                attempt: 3,
                limit: 3,
                reason: reason.clone(),
                state: RetryState::Unsent,
            };
            spent.advice()
        }));
        for reason in reasons {
            let told = for_the_parent(&reason);
            for person in ["Open the child", "Check the child"] {
                assert!(!told.contains(person), "{told}");
            }
            assert_eq!(told == reason, !reason.contains("the child thread"), "{told}");
        }
    }

    #[test]
    fn a_reason_is_always_ours_and_an_unknown_cause_says_so() {
        for reason in [
            TOOLS,
            ACCESS,
            MODEL,
            SANDBOX,
            START,
            SETTINGS,
            HOOKS,
            SERVERS,
            FEATURES,
            VERSION,
            STOPPED,
            SUPPORT,
            RECORD,
            CUSTOMIZED,
            TASK_TOOLS,
            CHANGED,
            HELPER,
            BACKGROUND,
            UNSEEN_WORK,
            SETTINGS_CHANGED,
            TOOLS_CHANGED,
            SERVERS_CHANGED,
            MODE_CHANGED,
            FOLDER_CHECK,
            UNAVAILABLE,
            INDEPENDENT,
        ] {
            assert_eq!(explanation(Some(reason), true), reason);
        }
        let named = format!("{FEATURES} Feature: private_name.");
        assert_eq!(explanation(Some(&named), true), FEATURES);
        for (reason, expected) in [
            (DelegateStatus::NotSignedIn.label(), "needs a sign-in"),
            (DelegateStatus::SignInUnknown.label(), "Check harnesses"),
            (DelegateStatus::DelegationOff.label(), "Delegation is disabled"),
            (DelegateStatus::ProjectRestricted.label(), "Delegation is disabled"),
            ("The task folder could not be checked.", "folder could not be verified"),
            ("The harness exited unexpectedly.", "exited unexpectedly"),
        ] {
            assert!(explanation(Some(reason), true).contains(expected), "{reason}");
        }
        let own = "Codex access has changed. Choose access before continuing this thread.";
        for checked in [false, true] {
            assert_eq!(super::explanation(Some(own), true, None, None, checked, !checked), own);
            assert_ne!(super::explanation(Some(own), false, None, None, checked, !checked), own);
        }
        for private in [Some("Private detail in a personal folder"), Some(""), None] {
            assert!(explanation(private, true).contains("cause is unknown"));
            assert!(explanation(private, false).contains("failed during setup"));
        }
    }
}
