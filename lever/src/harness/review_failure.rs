use crowbar_protocol::lever::ReviewStatus;

pub(crate) const TOOLS: &str = "The harness could not verify the folder, Model, effort and read-only tools. Check the instance settings. An update to the harness can also cause this.";
pub(crate) const ACCESS: &str =
    "Read-only access could not be verified. Check the child thread and the instance settings.";
pub(crate) const MODEL: &str = "The requested Model or effort is unavailable. Check the choices in Lever Settings.";
pub(crate) const SANDBOX: &str =
    "Command isolation could not be verified. Check the harness and sandbox tools before trying again.";
pub(crate) const START: &str =
    "Claude Code exited before the command review began. Check its sign-in and the sandbox tools before trying again.";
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
pub(crate) const DISCUSSION: &str =
    "The harness could not verify the task message tools. Check the instance’s tool servers.";
pub(crate) const DESKTOP: &str =
    "The harness could not verify the desktop tools for this task. Check the instance’s tool servers.";
pub(crate) const WORKSPACE: &str = "The desktop task lost its workspace or access. No message was sent.";
pub(crate) const FOLDER_CHECK: &str =
    "Lever could not check the folder in time, so no message was sent. Try again shortly.";
pub(crate) const TURNED_OFF: &str =
    "The harness was turned off before the task could start. Check it in Lever Settings.";
pub(crate) const CHANGED: &str = "The session’s access changed. Check the child thread before starting another task.";

pub(crate) fn explanation(error: Option<&str>, checked_folder: bool) -> &'static str {
    match error {
        Some(
            TOOLS
            | "The harness could not verify the folder, Model, effort and read-only tools. Check the instance settings.",
        ) => TOOLS,
        Some(ACCESS | "The live session does not match the requested read-only settings.") => ACCESS,
        Some(MODEL) => MODEL,
        Some(CHANGED) => CHANGED,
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
        Some(DISCUSSION) => DISCUSSION,
        Some(DESKTOP) => DESKTOP,
        Some(WORKSPACE) => WORKSPACE,
        Some(FOLDER_CHECK) => FOLDER_CHECK,
        Some(TURNED_OFF) => TURNED_OFF,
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
            if reason == ReviewStatus::DelegationOff.label() || reason == ReviewStatus::ProjectRestricted.label() =>
        {
            "Delegation is disabled for this task. Check the project and instance in Lever Settings."
        }
        Some(reason) if reason == ReviewStatus::NotSignedIn.label() => {
            "The harness needs a sign-in. Open Lever Settings to connect it."
        }
        _ if !checked_folder => "The task failed during setup. Open the child thread to check what happened.",
        _ => "The cause is unknown. Open the child thread to check its work.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            DISCUSSION,
            DESKTOP,
            WORKSPACE,
            CHANGED,
            FOLDER_CHECK,
            TURNED_OFF,
        ] {
            assert_eq!(explanation(Some(reason), true), reason);
        }
        let named = format!("{FEATURES} Feature: private_name.");
        assert_eq!(explanation(Some(&named), true), FEATURES);
        for (reason, expected) in [
            (
                "The harness could not verify the folder, Model, effort and read-only tools. Check the instance settings.",
                "update to the harness",
            ),
            (ReviewStatus::NotSignedIn.label(), "needs a sign-in"),
            (ReviewStatus::DelegationOff.label(), "Delegation is disabled"),
            (ReviewStatus::ProjectRestricted.label(), "Delegation is disabled"),
            ("The task folder could not be checked.", "folder could not be verified"),
            ("The harness exited unexpectedly.", "exited unexpectedly"),
        ] {
            assert!(explanation(Some(reason), true).contains(expected), "{reason}");
        }
        for private in [Some("Private detail in a personal folder"), Some(""), None] {
            assert!(explanation(private, true).contains("cause is unknown"));
            assert!(explanation(private, false).contains("failed during setup"));
        }
    }
}
