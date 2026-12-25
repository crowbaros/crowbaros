use crate::harness::{HarnessConfig, HarnessSpawnError, LimitedSession, resolve_executable, task_failure};
use crowbar_protocol::lever::{CLAUDE_CONFIG_DIR_ENV, DelegateAccess, HarnessInstanceConfig};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};

const BWRAP: &str = "/usr/bin/bwrap";
const SOCAT: &str = "/usr/bin/socat";
const SCRATCH: &str = "/tmp/lever-scratch";
const SYSTEM_PATH: &str = "/usr/bin:/bin";

pub(super) fn supported_version(version: Option<&str>) -> bool {
    version
        .and_then(crate::version::parse_semver)
        .is_some_and(|v| v >= (2, 1, 353))
}

fn helpers_available() -> bool {
    [BWRAP, SOCAT, "/usr/bin/rg"]
        .iter()
        .all(|program| resolve_executable(program, &[]).is_some())
}

fn separate(path: &Path, other: &Path) -> bool {
    !path.starts_with(other) && !other.starts_with(path)
}

fn mountable(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
        && path
            .to_str()
            .is_some_and(|s| !s.contains(['*', '?', '[', ']', '\\']) && !s.contains(char::is_control))
        && [
            "/proc",
            "/sys",
            "/dev",
            "/etc",
            "/usr",
            "/bin",
            "/lib",
            "/lib64",
            "/run",
            "/var/run",
            "/tmp/claude",
            SCRATCH,
        ]
        .iter()
        .all(|base| separate(path, Path::new(base)))
}

fn folders(cwd: &Path, home: &Path, config: &Path) -> bool {
    mountable(cwd)
        && mountable(home)
        && mountable(config)
        && separate(cwd, config)
        && !home.starts_with(cwd)
        && !home.starts_with(config)
        && separate(cwd, &home.join(".claude.json"))
        && separate(config, &home.join(".claude.json"))
}

pub(crate) fn offered(instance: &HarnessInstanceConfig, version: Option<&str>, cwd: &str) -> bool {
    if !supported_version(version) || !helpers_available() {
        return false;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let home = crate::harness::instance_home_dir(instance, &home);
    let config = instance.claude_home(&home);
    folders(Path::new(cwd), &home, &config)
        && config.is_dir()
        && config.canonicalize().is_ok_and(|path| path == config)
        && !hidden_location(instance)
        && !instance.sensitive_env.iter().any(|key| key == "PATH")
}

fn hidden_location(instance: &HarnessInstanceConfig) -> bool {
    instance
        .sensitive_env
        .iter()
        .any(|key| matches!(key.as_str(), "HOME" | CLAUDE_CONFIG_DIR_ENV))
}

pub(crate) fn may_save_inside(instance: &HarnessInstanceConfig, cwd: &str) -> bool {
    if hidden_location(instance) {
        return true;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let home = crate::harness::instance_home_dir(instance, &home);
    holds(Path::new(cwd), &instance.claude_home(&home))
}

fn holds(folder: &Path, account: &Path) -> bool {
    let actual = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    folder.is_absolute() && actual(account).starts_with(actual(folder))
}

fn account_folder(env: &mut Vec<(String, String)>, home: &Path) -> PathBuf {
    env.retain(|(name, value)| name != CLAUDE_CONFIG_DIR_ENV || !value.trim().is_empty());
    env.iter().find(|(name, _)| name == CLAUDE_CONFIG_DIR_ENV).map_or_else(
        || home.join(".claude"),
        |(_, path)| crowbar_protocol::lever::expand_tilde_from(path.trim(), Some(home.as_os_str())),
    )
}

fn resolver(config: &Path) -> Option<String> {
    let target = config.canonicalize().ok()?;
    (target.is_file() && !target.starts_with("/etc")).then(|| target.to_str().map(str::to_owned))?
}

pub(super) struct Sandbox {
    wrapper: Vec<String>,
    pub(super) env: Vec<(String, String)>,
    pub(super) settings: Value,
}

impl Sandbox {
    pub(super) fn prepare(
        session: &LimitedSession,
        config: &HarnessConfig,
        home: &Path,
        mut env: Vec<(String, String)>,
    ) -> Result<Self, HarnessSpawnError> {
        let unavailable = || HarnessSpawnError::Harness(task_failure::SANDBOX.into());
        let cwd = Path::new(&session.cwd);
        let account = account_folder(&mut env, home);

        if session.access != Some(DelegateAccess::CommandsWithScratch)
            || !helpers_available()
            || !folders(cwd, home, &account)
            || !account.is_dir()
            || !account.canonicalize().is_ok_and(|actual| actual == account)
            || !cwd.canonicalize().is_ok_and(|actual| actual == cwd)
        {
            return Err(unavailable());
        }
        let home = home.to_str().ok_or_else(unavailable)?;
        let account = account.to_str().ok_or_else(unavailable)?;
        let program = resolve_executable(&config.program, &config.env)
            .filter(|path| {
                path.is_absolute()
                    && separate(cwd, path)
                    && path.canonicalize().is_ok_and(|target| separate(cwd, &target))
            })
            .ok_or_else(unavailable)?;
        let program = program.to_str().ok_or_else(unavailable)?;
        let state = format!("{home}/.claude.json");
        let global_state = (!env.iter().any(|(name, _)| name == CLAUDE_CONFIG_DIR_ENV)).then_some(state.as_str());
        let wrapper = Self::command(
            program,
            &session.cwd,
            home,
            account,
            global_state,
            resolver(Path::new("/etc/resolv.conf")).as_deref(),
        );
        let deny = Self::environment(&mut env, home, account);
        let settings = Self::settings(&session.cwd, account, &state, &deny);
        Ok(Self { wrapper, env, settings })
    }

    fn command(
        program: &str,
        cwd: &str,
        home: &str,
        account: &str,
        state: Option<&str>,
        resolver: Option<&str>,
    ) -> Vec<String> {
        let mut wrapper: Vec<String> = [
            "--die-with-parent",
            "--unshare-pid",
            "--unshare-ipc",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind",
            "/etc",
            "/etc",
            "--ro-bind",
            "/bin",
            "/bin",
            "--ro-bind-try",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/run",
            "--dir",
            SCRATCH,
            "--dir",
            home,
            "--bind",
            account,
            account,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if let Some(resolver) = resolver {
            wrapper.extend(["--ro-bind", resolver, resolver].map(str::to_owned));
        }
        if let Some(state) = state {
            wrapper.extend(["--ro-bind-try".into(), state.into(), state.into()]);
        }
        if !Path::new(program).starts_with("/usr") {
            wrapper.extend(["--ro-bind".into(), program.into(), program.into()]);
        }
        wrapper.extend(["--ro-bind", cwd, cwd, "--chdir", cwd, "--", program].map(str::to_owned));
        wrapper
    }

    fn environment(env: &mut Vec<(String, String)>, home: &str, account: &str) -> Vec<Value> {
        for name in super::probe::CLAUDE_CODE_SIGNIN_VARS
            .iter()
            .copied()
            .chain(["ANTHROPIC_BASE_URL"])
        {
            if !env.iter().any(|(key, _)| key == name)
                && let Ok(value) = std::env::var(name)
            {
                env.push((name.into(), value));
            }
        }
        env.retain(|(key, _)| {
            !matches!(
                key.as_str(),
                "HOME"
                    | "PATH"
                    | "PWD"
                    | "OLDPWD"
                    | "WAYLAND_DISPLAY"
                    | "DISPLAY"
                    | "XDG_RUNTIME_DIR"
                    | "DBUS_SESSION_BUS_ADDRESS"
                    | crate::actions::ENV_THREAD_ID
                    | "TMPDIR"
                    | "CLAUDE_CODE_TMPDIR"
                    | "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"
                    | "GIT_OPTIONAL_LOCKS"
                    | "GIT_CONFIG_GLOBAL"
                    | "GIT_CONFIG_NOSYSTEM"
                    | "BASH_ENV"
                    | "ENV"
                    | "SHELL"
                    | "LD_PRELOAD"
                    | "LD_LIBRARY_PATH"
            )
        });
        for (key, value) in env.iter_mut() {
            if key == CLAUDE_CONFIG_DIR_ENV {
                account.clone_into(value);
            }
        }
        let deny: Vec<Value> = env.iter().map(|(key, _)| json!({"name":key,"mode":"deny"})).collect();
        env.extend(
            [
                ("HOME", home),
                ("PATH", SYSTEM_PATH),
                ("SHELL", "/bin/bash"),
                ("TMPDIR", SCRATCH),
                ("CLAUDE_CODE_TMPDIR", SCRATCH),
                ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
                ("GIT_OPTIONAL_LOCKS", "0"),
                ("GIT_CONFIG_GLOBAL", "/dev/null"),
                ("GIT_CONFIG_NOSYSTEM", "1"),
            ]
            .map(|(key, value)| (key.into(), value.into())),
        );
        deny
    }

    fn settings(cwd: &str, account: &str, state: &str, deny: &[Value]) -> Value {
        json!({
            "disableAllHooks":true,
            "permissions":{"blockReadsOutsideWorkingDirectories":true},
            "sandbox":{
                "enabled":true, "failIfUnavailable":true, "autoAllowBashIfSandboxed":true,
                "allowUnsandboxedCommands":false, "excludedCommands":[],
                "network":{"allowedDomains":[],"strictAllowlist":true},
                "filesystem":{"denyWrite":[cwd,account,"~/.npm","/tmp/claude"],
                    "denyRead":[account,state,"/run","/var/run"],"allowWrite":[SCRATCH]},
                "credentials":{"envVars":deny}
            }
        })
    }

    pub(super) fn wrap(&self, args: &mut Vec<String>) -> &'static str {
        args.splice(0..0, self.wrapper.iter().cloned());
        BWRAP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_require_a_known_version_and_disjoint_folders() {
        for version in [None, Some("unknown"), Some("2.1.345"), Some("2.1.352")] {
            assert!(!supported_version(version));
        }
        assert!(supported_version(Some("2.1.353")));
        let home = Path::new("/home/person");
        let account = home.join(".claude");
        for folder in [
            "/",
            "/home",
            "/home/person",
            "/home/person/.claude",
            "/home/person/.claude/sessions",
            "/home/person/.claude.json",
            "/tmp",
            SCRATCH,
            "/tmp/lever-scratch/sub",
            "/usr/share",
            "/proc",
            "/dev",
            "/run",
            "/project/../project",
            "/project/*",
            "/project/[temp]",
            "/project/\n",
            "project",
        ] {
            assert!(!folders(Path::new(folder), home, &account), "{folder:?}");
        }
        let work = home.join("a project");
        assert!(!folders(&work, home, &work.join("account")));
        assert!(folders(&work, home, &account));
        assert!(folders(Path::new("/tmp/project"), home, &account));
    }

    #[test]
    fn only_the_account_is_mounted_writable_and_commands_cannot_read_it() {
        let home = "/home/person";
        let account = "/home/person/.claude";
        let state = "/home/person/.claude.json";
        let cwd = "/home/person/work";
        let args = Sandbox::command(
            "/usr/bin/claude",
            cwd,
            home,
            account,
            Some(state),
            Some("/run/resolver/address"),
        );
        let binds: Vec<_> = args.windows(3).filter(|a| a[0] == "--bind").collect();
        assert_eq!(binds, [&["--bind", account, account]]);
        assert!(args.windows(3).any(|a| a == ["--ro-bind", cwd, cwd]));
        assert!(args.windows(3).any(|a| a == ["--ro-bind-try", state, state]));
        assert!(args.windows(2).any(|a| a == ["--tmpfs", "/tmp"]));
        let empty_run = args.windows(2).position(|a| a == ["--tmpfs", "/run"]).unwrap();
        let resolver = args
            .windows(3)
            .position(|a| a == ["--ro-bind", "/run/resolver/address", "/run/resolver/address"])
            .unwrap();
        assert!(resolver > empty_run);
        assert!(args.windows(2).any(|a| a == ["--dir", SCRATCH]));
        for flag in ["--die-with-parent", "--unshare-pid", "--unshare-ipc"] {
            assert!(args.iter().any(|a| a == flag));
        }
        let mut env = vec![
            ("EXAMPLE_SENTINEL".into(), "excluded-value".into()),
            ("BASH_ENV".into(), "unwanted".into()),
            ("PATH".into(), "unwanted".into()),
            ("WAYLAND_DISPLAY".into(), "unwanted".into()),
            ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS".into(), "unwanted".into()),
        ];
        let deny = Sandbox::environment(&mut env, home, account);
        assert!(!env.iter().any(|(_, value)| value == "unwanted"));
        assert!(env.contains(&("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS".into(), "1".into())));
        assert!(deny.contains(&json!({"name":"EXAMPLE_SENTINEL","mode":"deny"})));
        let settings = Sandbox::settings(cwd, account, state, &deny);
        assert!(!settings.to_string().contains("excluded-value"));
        assert_eq!(settings["permissions"]["blockReadsOutsideWorkingDirectories"], true);
        let sandbox = &settings["sandbox"];
        assert_eq!(sandbox["allowUnsandboxedCommands"], false);
        assert_eq!(sandbox["failIfUnavailable"], true);
        assert_eq!(sandbox["credentials"]["envVars"], json!(deny));
        assert_eq!(sandbox["network"], json!({"allowedDomains":[],"strictAllowlist":true}));
        assert_eq!(sandbox["filesystem"]["allowWrite"], json!([SCRATCH]));
        for path in [account, state] {
            assert!(
                sandbox["filesystem"]["denyRead"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(path))
            );
        }
    }

    #[test]
    fn only_a_resolver_file_kept_outside_etc_is_mounted() {
        let dir = std::env::temp_dir().join(format!("lever-resolver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.canonicalize().unwrap().join("address");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(resolver(&link), None);
        std::fs::write(&file, "").unwrap();
        assert_eq!(resolver(&link), Some(file.to_str().unwrap().to_owned()));
        assert_eq!(resolver(Path::new("/etc/passwd")), None);
        assert_eq!(resolver(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_that_holds_the_account_is_reported() {
        let account = Path::new("/home/person/.claude");
        for folder in ["/home/person", "/home/person/.claude", "/"] {
            assert!(holds(Path::new(folder), account), "{folder}");
        }
        for folder in ["/home/person/work", "/home/person/.claude/projects", "/home/other", ""] {
            assert!(!holds(Path::new(folder), account), "{folder:?}");
        }
    }

    #[test]
    fn an_empty_account_setting_uses_the_folder_discovery_checked() {
        let home = Path::new("/home/person");
        let mut env = vec![(CLAUDE_CONFIG_DIR_ENV.to_owned(), " ".to_owned())];
        assert_eq!(account_folder(&mut env, home), home.join(".claude"));
        assert!(env.is_empty());
        env.push((CLAUDE_CONFIG_DIR_ENV.to_owned(), "~/other".to_owned()));
        assert_eq!(account_folder(&mut env, home), home.join("other"));
        assert_eq!(env.len(), 1);
    }
}
