use super::KIND;
use crate::harness::{AccountAnswer, AccountProbe, AccountRequest, HarnessConfig};
use crate::sys::{self, WorkerChild};
use crowbar_protocol::lever::{ANTIGRAVITY_INHERITED_ENV, HarnessInstanceConfig};
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_ERROR_BYTES: u64 = 4096;
const SIGNED_OUT: &str = "Error: not signed in";
const NO_KEYRING_ENTRY: &str = "secret not found in keyring";
const SAVED_SIGN_IN: &str = "antigravity-cli/antigravity-oauth-token";
const SETTINGS: &str = "antigravity-cli/settings.json";
const ARGS_WITHOUT_CREDENTIALS: [&str; 5] = [
    "acp",
    "--stdio",
    "--sandbox",
    "--disable-telemetry",
    "--disable_telemetry",
];
const CREDENTIAL_SETTINGS: [&str; 2] = ["\"modelProvider\"", "\"gateway\""];

pub(super) fn probe(
    program: &Path,
    instance: &HarnessInstanceConfig,
    env: &[(String, String)],
    timeout: Duration,
) -> Option<AccountProbe> {
    if !instance
        .args
        .iter()
        .all(|arg| ARGS_WITHOUT_CREDENTIALS.contains(&arg.as_str()))
    {
        return None;
    }
    let config = HarnessConfig {
        id: instance.id.clone(),
        name: KIND.label().into(),
        kind: KIND,
        program: program.to_str()?.into(),
        args: instance.effective_args(),
        env: env.to_vec(),
        watch_paths: Vec::new(),
    };
    let home = config.home_dir();
    let (own, usual) = (super::session_folder(&config, &home), home.join(".gemini"));
    let own_folder = own != usual;
    if own_folder && [own, usual].iter().any(|folder| picks_credentials(folder)) {
        return None;
    }
    let args = ["login".into(), "--status".into()];
    let mut cmd = config.command(&args, &config.env, ANTIGRAVITY_INHERITED_ENV);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let request = AccountRequest::start();
    let mut worker = WorkerChild::spawn(cmd).ok()?;
    let stderr = worker.child().stderr.take()?;
    sys::set_nonblocking(stderr.as_raw_fd()).ok()?;
    let timeout = timeout.min(TIMEOUT);
    let started = Instant::now();
    let status = worker.finish(timeout)?;
    if started.elapsed() >= timeout {
        return None;
    }
    let mut said = Vec::new();
    let _ = stderr.take(MAX_ERROR_BYTES).read_to_end(&mut said);
    let authenticated = signed_in(status.code()?, &String::from_utf8_lossy(&said))?;
    if own_folder && !authenticated {
        return None;
    }
    Some(AccountProbe {
        request,
        answer: Some(AccountAnswer {
            identity: None,
            authenticated,
            signed_in_as: None,
        }),
        version: None,
    })
}

fn picks_credentials(folder: &Path) -> bool {
    folder.join(SAVED_SIGN_IN).exists()
        || match std::fs::read_to_string(folder.join(SETTINGS)) {
            Ok(settings) => CREDENTIAL_SETTINGS.iter().any(|name| settings.contains(name)),
            Err(err) => err.kind() != ErrorKind::NotFound,
        }
}

fn signed_in(code: i32, stderr: &str) -> Option<bool> {
    let (answer, other): (Vec<&str>, Vec<&str>) = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .partition(|line| line.starts_with(SIGNED_OUT));
    match code {
        0 => Some(true),
        1 if !answer.is_empty() && other.iter().all(|line| line.ends_with(NO_KEYRING_ENTRY)) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOT_SIGNED_IN: &str = "Error: not signed in; run 'agy login' to sign in\n";

    #[test]
    fn only_the_clis_own_answer_with_nothing_wrong_counts_as_signed_out() {
        assert_eq!(signed_in(0, ""), Some(true));
        assert_eq!(signed_in(1, NOT_SIGNED_IN), Some(false));
        let warned =
            |why: &str| format!("W1223 09:00:00.000000       1 composite_token_storage.go:905] {why}\n{NOT_SIGNED_IN}");
        let missing = "Failed to load stored token from keyring, falling back to file: secret not found in keyring";
        assert_eq!(signed_in(1, &warned(missing)), Some(false));
        for trouble in [
            "Failed to load stored token from keyring, falling back to file: dial unix /nonexistent: connect: no such file or directory",
            "Failed to load stored token from keyring, falling back to file: dbus: invalid bus address (no transport)",
            "Keyring LoadStoredToken timed out after 5s, falling back to file storage",
            "Something this check does not know",
        ] {
            assert_eq!(signed_in(1, &warned(trouble)), None, "{trouble}");
        }
        for said in [
            "",
            "Error: failed to load saved credentials: failed to unmarshal token",
            "Error: application default credentials (ADC) are not configured or invalid",
            "Error: flags provided but not defined: -status",
        ] {
            assert_eq!(signed_in(1, said), None, "{said}");
        }
        for code in (2..=255).chain([-1]) {
            assert_eq!(signed_in(code, NOT_SIGNED_IN), None, "{code}");
        }
    }
}
