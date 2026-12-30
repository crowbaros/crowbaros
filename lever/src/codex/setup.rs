use crate::harness::{
    AccountIdentity, AccountProbe, AccountRequest, FirstTitleTiming, GuidanceFiles, HarnessConfig, HarnessKindSpec,
    InstructionChannel, PersonSettings, SettingsAbove, SettingsFiles, canonicalize_best_effort, texts_in,
};
use crate::shared_mcp::import::{Definition, Source};
use crate::sys::{self, WorkerChild};
use crowbar_protocol::lever::{
    CODEX_HOME_ENV, CODEX_INSTANCE_ID, DEFAULT_CODEX_PROGRAM, HarnessInstanceConfig, HarnessKind,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout};
use std::time::{Duration, Instant};

const KIND: HarnessKind = HarnessKind::Codex;

pub(super) fn prepare_home(env: &[(String, String)]) -> io::Result<()> {
    if let Some((_, dir)) = env.iter().find(|(key, _)| key == CODEX_HOME_ENV) {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    Ok(())
}

pub(crate) fn builtin_instance() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: CODEX_INSTANCE_ID.into(),
        kind: KIND,
        name: KIND.label().into(),
        accent: KIND.default_accent().into(),
        enabled: false,
        program: DEFAULT_CODEX_PROGRAM.into(),
        config_dir: None,
        args: Vec::new(),
        env: Default::default(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: Default::default(),
        watch_paths: Vec::new(),
    }
}

pub(crate) const HARNESS_SPEC: HarnessKindSpec = HarnessKindSpec {
    identifies_task_caller: true,
    limited_efforts: &["low", "medium", "high", "xhigh", "max"],
    default_accent: KIND.default_accent(),
    builtin_id: Some(CODEX_INSTANCE_ID),
    allow_builtin_suffix: true,
    builtin_instance: Some(builtin_instance),
    isolates_added_config_dir: KIND.isolates_added_config_dir(),
    supports_free_hosted_models: KIND.supports_free_hosted_models(),
    tracks_signin: KIND.tracks_signin(),
    live_models_imply_signin: false,
    min_version: Some((0, 177, 0)),
    version_args: |instance| Some(&instance.args),
    version_probe_scrub_inherited_env: &[CODEX_HOME_ENV],
    version_probe_keep_configured_env: &[CODEX_HOME_ENV],
    signin_env_vars: &[],
    detect_local_signin: |_, _| None,
    account_probe_needs_keyring: true,
    signin_in_keyring: false,
    probe_account: Some(probe_account),
    small_title_model: None,
    first_title_timing: FirstTitleTiming::OnFirstTurnDoneIfUntitled,
    spawn: super::spawn,
    sweep_at_start: None,
    also_reads_skills: &[".agents/skills"],
    instructions: InstructionChannel::History,
    guidance_files: GuidanceFiles {
        names: &[&["AGENTS.override.md", "AGENTS.md"]],
        within_repository: true,
    },
    settings_files: SettingsFiles {
        names: &[".codex/config.toml", ".codex/hooks.json", ".codex/rules"],
        loads: &[".codex"],
        code: &[],
        above: SettingsAbove::Repository,
        adds: &[(".codex/agents", SettingsAbove::Repository)],
        limits: None,
        uses: |_, text| {
            let hooks = Some(text).filter(|text| text.contains("hooks"));
            let read = hooks.map(|text| {
                serde_json::from_str(text).map_or_else(|_| vec![text.to_owned()], |hooks| texts_in(&hooks))
            });
            read.unwrap_or_default()
        },
    },
    person_settings: |config| PersonSettings {
        home: config.home_dir(),
        folders: vec![configured_home(config)],
        files: Vec::new(),
        variables: Vec::new(),
    },
    person_settings_variables: &["HOME", CODEX_HOME_ENV],
    skills_dir: |instance, home, _| Some(instance.codex_home(home).join("skills")),
    continuation_key: |instance, home| store_key(&instance.id, &instance.codex_home(home)),
    default_mode: KIND.default_mode(),
    known_modes: &[
        "read-only",
        "workspace-write",
        "workspace-write+automatic",
        "unrestricted",
    ],
    models_follow_cwd: true,
    typed_switch: Some(super::extras::typed_switch),
    native_image_generator: None,
};

fn store_key(instance: &str, path: &Path) -> String {
    let mut hash = Sha256::new();
    hash.update(instance);
    hash.update([0]);
    hash.update(canonicalize_best_effort(path).as_os_str().as_encoded_bytes());
    format!("codex:{:x}", hash.finalize())
}

pub(crate) fn plausible_account_key(store: &str, saved: &str) -> bool {
    saved != store
        && saved
            .strip_prefix("codex:")
            .is_some_and(|key| key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub(super) fn configured_home(config: &HarnessConfig) -> PathBuf {
    let set = config.env.iter().find(|(name, _)| name == CODEX_HOME_ENV);
    set.map_or_else(|| config.home_dir().join(".codex"), |(_, folder)| folder.into())
}

pub(crate) fn import_mcp(config: &HarnessConfig, source: &mut Source<'_>) {
    let path = configured_home(config).join("config.toml");
    let mut source = source.scope("config.toml");
    let Some(document) = source.file(&path, |text| toml::from_str(text).ok()) else {
        return;
    };
    source.servers(&document, "mcp_servers", |entry| {
        let definition = if let Some(command) = entry.get("command") {
            Definition::only(entry, &["command", "args", "env", "enabled"])?;
            Definition::command(command, entry.get("args"), entry.get("env"))?
        } else if let Some(url) = entry.get("url") {
            Definition::only(entry, &["url", "http_headers", "enabled"])?;
            Definition::http(url, entry.get("http_headers"))?
        } else {
            return Err("This Codex entry has no command or URL.");
        };
        definition.switch(entry, "enabled", false)
    });
}

pub(crate) fn configured_store(config: &HarnessConfig) -> io::Result<String> {
    let (_, path) = config
        .env
        .iter()
        .find(|(k, _)| k == CODEX_HOME_ENV)
        .ok_or_else(|| io::Error::other("Codex requires an instance home."))?;
    Ok(store_key(&config.id, Path::new(path)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountResponse {
    account: Option<Account>,
    requires_openai_auth: bool,
    user_id: Option<String>,
    workspace_routing: Option<WorkspaceRouting>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceRouting {
    chatgpt_account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    #[serde(rename = "type")]
    kind: String,
    email: Option<String>,
    workspace_name: Option<String>,
}

impl AccountResponse {
    pub(super) fn authenticated(&self) -> bool {
        !self.requires_openai_auth || self.account.as_ref().is_some_and(|a| !a.kind.is_empty())
    }

    pub(super) fn continuation_key(&self, store: &str) -> String {
        let account = self.account.as_ref();
        let user = self.user_id.as_ref().or_else(|| account?.email.as_ref());
        let workspace = self
            .workspace_routing
            .as_ref()
            .map(|r| &r.chatgpt_account_id)
            .or_else(|| account?.workspace_name.as_ref());
        let scope = json!([store, account.map(|a| &a.kind), user, workspace]);
        format!("codex:{:x}", Sha256::digest(scope.to_string()))
    }

    fn status(self, store: String, request: AccountRequest) -> AccountProbe {
        let authenticated = self.authenticated();
        let identity = authenticated.then(|| AccountIdentity {
            continuation_key: self.continuation_key(&store),
            store,
        });
        let signed_in_as = self
            .account
            .filter(|a| a.kind == "chatgpt")
            .and_then(|a| a.email)
            .filter(|label| label.len() <= 254 && label.contains('@') && !label.chars().any(char::is_control));
        AccountProbe {
            request,
            identity,
            authenticated,
            signed_in_as,
            version: None,
        }
    }
}

fn probe_account(
    program: &Path,
    instance: &HarnessInstanceConfig,
    env: &[(String, String)],
    timeout: Duration,
) -> Option<AccountProbe> {
    let config = HarnessConfig {
        id: instance.id.clone(),
        name: KIND.label().into(),
        kind: KIND,
        program: program.to_str()?.into(),
        args: instance.args.clone(),
        env: env.to_vec(),
        watch_paths: Vec::new(),
    };
    let mut probe = Probe::start(&config, timeout).ok()?;
    let request = AccountRequest::start();
    let account = probe.account().ok()?;
    Some(account.status(configured_store(&config).ok()?, request))
}

pub(super) struct Probe {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _worker: WorkerChild,
    deadline: Instant,
    id: u64,
}

impl Probe {
    pub(super) fn start(config: &HarnessConfig, timeout: Duration) -> io::Result<Self> {
        Self::start_until(config, Instant::now() + timeout)
    }

    pub(super) fn start_until(config: &HarnessConfig, deadline: Instant) -> io::Result<Self> {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        prepare_home(&config.env)?;
        let mut worker = WorkerChild::spawn(super::command(config))?;
        let input = worker
            .child()
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing input"))?;
        let output = worker
            .child()
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing output"))?;
        sys::set_nonblocking(input.as_raw_fd())?;
        sys::set_nonblocking(output.as_raw_fd())?;
        let mut probe = Self {
            input,
            output: BufReader::new(output),
            _worker: worker,
            deadline,
            id: 0,
        };
        probe.exchange(super::initialize())?;
        writeln!(probe.input, "{}", json!({"method":"initialized","params":{}}))?;
        Ok(probe)
    }

    pub(super) fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub(super) fn account(&mut self) -> io::Result<AccountResponse> {
        let result = self.request("account/read", json!({"refreshToken":false}))?;
        Ok(serde_json::from_value(result)?)
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.id += 1;
        self.exchange(json!({"id":self.id,"method":method,"params":params}))
    }

    fn exchange(&mut self, message: Value) -> io::Result<Value> {
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        writeln!(self.input, "{message}")?;
        let mut line = Vec::new();
        loop {
            let left = self
                .deadline
                .checked_duration_since(Instant::now())
                .ok_or(io::ErrorKind::TimedOut)?;
            let chunk = match self.output.fill_buf() {
                Ok([]) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(chunk) => chunk,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let mut fd = [libc::pollfd {
                        fd: self.output.get_ref().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    }];
                    sys::poll(&mut fd, left.as_millis().clamp(1, i32::MAX as u128) as i32)?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let n = chunk
                .iter()
                .position(|b| *b == b'\n')
                .map_or(chunk.len(), |pos| pos + 1);
            if line.len() + n > 8 * 1024 * 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            line.extend_from_slice(&chunk[..n]);
            self.output.consume(n);
            if line.last() != Some(&b'\n') {
                continue;
            }
            let mut response: Value = serde_json::from_slice(&line)?;
            line.clear();
            if response.get("id").is_none() && response["method"].is_string() {
                continue;
            }
            if response["id"] != self.id || response.get("result").is_none() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(response["result"].take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{InstanceProber, SystemInstanceProber};
    use crate::settings;
    use crowbar_protocol::lever::InstanceState;
    use std::fs;

    #[test]
    fn what_codex_follows_everywhere_is_in_the_home_of_this_instance() {
        let mut config = settings::to_harness_config(&builtin_instance());
        for (name, value, folder) in [
            ("HOME", "/home/book", "/home/book/.codex"),
            (CODEX_HOME_ENV, "/home/book/work", "/home/book/work"),
        ] {
            config.env.retain(|(set, _)| set != CODEX_HOME_ENV);
            config.env.push((name.into(), value.into()));
            let person = HARNESS_SPEC.person_settings(&config);
            assert_eq!(person.folders, [Path::new(folder)]);
            assert_eq!(person.home, Path::new("/home/book"));
        }
    }

    #[test]
    fn readiness_requires_an_account_only_when_the_provider_does() {
        let account_status = |result| {
            serde_json::from_value::<AccountResponse>(result)
                .ok()
                .map(|account| account.status("store".into(), AccountRequest::start()))
        };
        for (requires, expected) in [(true, false), (false, true)] {
            let result = json!({"requiresOpenaiAuth":requires,"account":null,"models":["visible"]});
            let probe = account_status(result).unwrap();
            assert_eq!(probe.authenticated, expected);
            assert_eq!(probe.identity.is_some(), expected);
        }
        let status =
            account_status(json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"test@example.org"}}))
                .unwrap();
        assert!(status.authenticated);
        assert_eq!(status.signed_in_as.as_deref(), Some("test@example.org"));
        assert!(account_status(json!({"account":null})).is_none());
        assert!(!crate::factory::describe(KIND).live_models_imply_signin);
    }

    #[test]
    fn continuation_keys_hide_account_details_and_distinguish_users_in_the_same_workspace() {
        let account = |user: &str| {
            serde_json::from_value::<AccountResponse>(json!({
                "account": {"type":"chatgpt", "email":"example@example.org"},
                "requiresOpenaiAuth":true, "userId":user,
                "workspaceRouting":{"chatgptAccountId":"workspace-1"}
            }))
            .unwrap()
        };
        let key = account("user-1").continuation_key("store-1");
        assert!(plausible_account_key("store-1", &key));
        assert!(!plausible_account_key(&key, &key));
        assert!(!plausible_account_key("store-1", "codex:invalid"));
        assert_ne!(key, account("user-2").continuation_key("store-1"));
        for field in ["workspace-1", "user-1", "store-1", "example@example.org"] {
            assert!(!key.contains(field));
        }
    }

    #[test]
    fn a_private_codex_home_needs_the_probed_account_and_the_resolved_store() {
        use crate::keyring::{Keyring, MemoryKeyring};
        let mut instance = builtin_instance();
        instance.sensitive_env = vec![CODEX_HOME_ENV.into()];
        let keys = MemoryKeyring::unlocked();
        let launch = || {
            let secrets = keys.read_env(&instance.id, &instance.sensitive_env).ok()?;
            Some(settings::to_harness_config_with_secrets(&instance, &secrets))
        };
        let configured = HARNESS_SPEC.continuation_key(&instance, Path::new("/tmp/ordinary"));
        let original = "/tmp/private-codex";
        keys.seed(&instance.id, CODEX_HOME_ENV, original);
        let store = configured_store(&launch().unwrap()).unwrap();
        let account: AccountResponse = serde_json::from_value(json!({
            "account": {"type":"chatgpt"}, "requiresOpenaiAuth":true, "userId":"example",
            "workspaceRouting":{"chatgptAccountId":"sample"}
        }))
        .unwrap();
        let saved = account.continuation_key(&store);
        assert!(!saved.contains(original));
        let identity = account.status(store.clone(), AccountRequest::start()).identity;
        let can_recover =
            |key: &str| crate::factory::can_resume_parent(&instance, Some(key), &configured, identity.as_ref(), launch);
        assert!(can_recover(&saved));
        assert!(!can_recover(&store));
        assert!(!crate::factory::can_resume_parent(
            &instance,
            Some(&saved),
            &configured,
            None,
            launch
        ));
        keys.seed(&instance.id, CODEX_HOME_ENV, "/tmp/replacement");
        assert!(!can_recover(&saved));
        keys.seed(&instance.id, CODEX_HOME_ENV, original);
        assert!(can_recover(&saved));
        keys.set_locked(true);
        assert!(!can_recover(&saved));
    }

    #[test]
    fn a_new_home_is_private_and_existing_permissions_are_preserved() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lever-codex-home-{}", sys::random_hex(6)));
        let env = [(CODEX_HOME_ENV.into(), dir.display().to_string())];
        prepare_home(&env).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        sys::chmod(&dir, 0o750).unwrap();
        prepare_home(&env).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o750);
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn instance_and_store_both_scope_continuation_and_skills() {
        let home = Path::new("/tmp/example");
        let mut instance = builtin_instance();
        let original = HARNESS_SPEC.continuation_key(&instance, home);
        instance.id = "work".into();
        let work = HARNESS_SPEC.continuation_key(&instance, home);
        assert_ne!(original, work);
        instance.config_dir = Some("~/work".into());
        assert_ne!(work, HARNESS_SPEC.continuation_key(&instance, home));
        assert_eq!(
            (HARNESS_SPEC.skills_dir)(&instance, home, home),
            Some(home.join("work/skills"))
        );
    }

    #[test]
    fn instance_arguments_and_home_reach_account_and_paginated_cli_probes() {
        let dir = std::env::temp_dir().join(format!("lever-codex-probe-{}", sys::random_hex(6)));
        fs::create_dir(&dir).unwrap();
        let program = dir.join("fixture");
        fs::write(&program,r#"#!/bin/sh
set -eu
test "$1" = "--profile" && test "$2" = "work" || exit 1
test "$CODEX_HOME/fixture" = "$0"
if test "$3" = "--version"; then
    echo "codex-cli $VERSION"
    exit 0
fi
test "$3" = app-server && test "$4" = --stdio || exit 1
read -r line
echo '{"id":0,"result":{}}'
read -r line
read -r line
case "$line" in *account/read*) ;; *) exit 1;; esac
printf '{"id":1,"result":{"requiresOpenaiAuth":%s,"account":null}}\n' "$REQUIRES_AUTH"
read -r line
case "$line" in *thread/list*) ;; *) exit 1;; esac
case "$line" in *'"currentAccountOnly":true'*) ;; *) exit 1;; esac
case "$line" in *'"sourceKinds":["cli","vscode"]'*) ;; *) exit 1;; esac
echo '{"id":2,"result":{"nextCursor":"page-two","data":[{"source":"cli","id":"first","cwd":"/tmp"},{"source":"appServer","id":"probe","cwd":"/tmp"},{"source":"cli","id":"sub","cwd":"/tmp","parentThreadId":"root"}]}}'
read -r line
case "$line" in *page-two*) ;; *) exit 1;; esac
echo '{"id":3,"result":{"nextCursor":null,"data":[{"source":"cli","id":"first","cwd":"/tmp"},{"source":"vscode","originator":"codex-tui","id":"second","cwd":"/tmp","name":"Work"}]}}'
"#).unwrap();
        sys::chmod(&program, 0o700).unwrap();
        let mut instance = HarnessInstanceConfig {
            enabled: true,
            program: program.display().to_string(),
            args: vec!["--profile".into(), "work".into()],
            config_dir: Some(dir.display().to_string()),
            ..builtin_instance()
        };
        instance.env.insert("REQUIRES_AUTH".into(), "true".into());
        let prober = SystemInstanceProber::default();
        instance.env.insert("VERSION".into(), "0.176.9".into());
        let refused = prober.probe(&instance);
        assert_eq!(refused.state, InstanceState::UnsupportedVersion);
        assert!(refused.state_detail.unwrap().contains("0.177.0 or newer"));
        for version in ["0.177.0", "0.180.0", "1.0.0", "unknown"] {
            instance.env.insert("VERSION".into(), version.into());
            assert_eq!(prober.probe(&instance).state, InstanceState::NotSignedIn, "{version}");
        }
        let keyring = crate::keyring::MemoryKeyring::unlocked();
        let prober = SystemInstanceProber::new(keyring.clone());
        instance.sensitive_env = vec!["REQUIRES_AUTH".into()];
        instance.env.remove("REQUIRES_AUTH");
        keyring.seed("another", "REQUIRES_AUTH", "false");
        keyring.seed(&instance.id, "REQUIRES_AUTH", "true");
        assert_eq!(prober.probe(&instance).state, InstanceState::NotSignedIn);
        keyring.seed(&instance.id, "REQUIRES_AUTH", "false");
        assert_eq!(prober.probe(&instance).state, InstanceState::SignedIn);
        keyring.set_locked(true);
        assert_eq!(prober.probe(&instance).state, InstanceState::Locked);
        keyring.set_locked(false);
        let discoverer = super::super::discoverer(
            &settings::to_harness_config(&instance),
            Some(keyring),
            instance.sensitive_env.clone(),
        )
        .unwrap();
        let sessions = discoverer.list_sessions().unwrap().sessions;
        assert_eq!(
            sessions
                .iter()
                .map(|s| s.harness_session_id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
