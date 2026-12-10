//! Synchronizes read-only OS skills from [`SYSTEM_SKILLS_DIR`] into the
//! person's shared `~/.agents/skills` directory and every configured harness
//! instance's skills directory.
//!
//! A person-owned folder, file, or symlink of the same name always wins; only
//! symlinks pointing into [`SYSTEM_SKILLS_DIR`] are managed or pruned.

use crate::factory;
use crowbar_protocol::lever::HarnessInstanceConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// System directory where Base installs read-only CrowbarOS agent skills.
pub const SYSTEM_SKILLS_DIR: &str = "/usr/share/crowbaros/skills";

const SKILL_MANIFEST: &str = "SKILL.md";

/// Synchronizer for read-only OS skills installed under `system_skills_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillsSync {
    system_skills_dir: PathBuf,
    home_dir: PathBuf,
    xdg_config_dir: PathBuf,
}

impl SkillsSync {
    /// Constructs a synchronizer over explicit directories.
    pub fn new(system_skills_dir: PathBuf, home_dir: PathBuf, xdg_config_dir: PathBuf) -> Self {
        Self {
            system_skills_dir,
            home_dir,
            xdg_config_dir,
        }
    }

    /// Constructs the production synchronizer from `HOME`, `XDG_CONFIG_HOME`,
    /// and [`SYSTEM_SKILLS_DIR`]. Returns `None` when `HOME` is unset or empty.
    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME").filter(|v| !v.is_empty())?;
        let home_dir = PathBuf::from(home);
        let xdg_config_dir = crowbar_fs::xdg_config_dir().unwrap_or_else(|_| home_dir.join(".config"));
        Some(Self::new(PathBuf::from(SYSTEM_SKILLS_DIR), home_dir, xdg_config_dir))
    }

    /// Synchronizes symlinks for every valid skill in `system_skills_dir` into
    /// `~/.agents/skills` and every active or existing configured harness
    /// instance's skills directory. Returns non-fatal warnings for logging.
    pub fn sync(&self, instances: &[HarnessInstanceConfig]) -> Vec<String> {
        let mut warnings = Vec::new();
        let system_skills = match read_system_skills(&self.system_skills_dir) {
            Ok(Some(skills)) => skills,
            Ok(None) => return warnings,
            Err(err) => {
                warnings.push(format!(
                    "system skills: could not read {}: {err}",
                    self.system_skills_dir.display()
                ));
                return warnings;
            }
        };

        let targets = self.target_dirs(instances);
        for target_dir in targets {
            sync_target_dir(&self.system_skills_dir, &system_skills, &target_dir, &mut warnings);
        }
        warnings
    }

    fn target_dirs(&self, instances: &[HarnessInstanceConfig]) -> BTreeSet<PathBuf> {
        let mut targets = BTreeSet::new();
        targets.insert(self.home_dir.join(".agents").join("skills"));
        for inst in instances {
            let Some(skills_dir) =
                (factory::describe(inst.kind).skills_dir)(inst, &self.home_dir, &self.xdg_config_dir)
            else {
                continue;
            };
            let config_present = skills_dir.exists() || skills_dir.parent().is_some_and(Path::exists);
            if inst.enabled || config_present {
                targets.insert(skills_dir);
            }
        }
        targets
    }
}

fn read_system_skills(system_skills_dir: &Path) -> io::Result<Option<BTreeMap<String, PathBuf>>> {
    let entries = match fs::read_dir(system_skills_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut skills = BTreeMap::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() && path.join(SKILL_MANIFEST).is_file() {
            skills.insert(name.to_string(), path);
        }
    }
    Ok(Some(skills))
}

fn sync_target_dir(
    system_skills_dir: &Path,
    system_skills: &BTreeMap<String, PathBuf>,
    target_dir: &Path,
    warnings: &mut Vec<String>,
) {
    if system_skills.is_empty() && !target_dir.exists() {
        return;
    }
    if let Err(err) = fs::create_dir_all(target_dir) {
        warnings.push(format!(
            "system skills: could not create {}: {err}",
            target_dir.display()
        ));
        return;
    }

    match fs::read_dir(target_dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_symlink() {
                    continue;
                }
                let entry_path = entry.path();
                let Ok(link_target) = fs::read_link(&entry_path) else {
                    continue;
                };
                if !link_target.starts_with(system_skills_dir) {
                    continue;
                }
                let expected = entry.file_name().to_str().and_then(|name| system_skills.get(name));
                if expected != Some(&link_target)
                    && let Err(err) = fs::remove_file(&entry_path)
                {
                    warnings.push(format!(
                        "system skills: could not prune {}: {err}",
                        entry_path.display()
                    ));
                }
            }
        }
        Err(err) => {
            warnings.push(format!("system skills: could not read {}: {err}", target_dir.display()));
            return;
        }
    }

    for (name, src_path) in system_skills {
        let dest = target_dir.join(name);
        match fs::symlink_metadata(&dest) {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if let Err(link_err) = symlink(src_path, &dest) {
                    warnings.push(format!(
                        "system skills: could not link {} -> {}: {link_err}",
                        dest.display(),
                        src_path.display()
                    ));
                }
            }
            Err(err) => {
                warnings.push(format!("system skills: could not inspect {}: {err}", dest.display()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory;
    use crowbar_protocol::lever::{CLAUDE_CONFIG_DIR_ENV, HarnessKind, InstanceModelsConfig, OPENCODE_CONFIG_DIR_ENV};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> io::Result<Self> {
            let n = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("crowbar-lever-skills-test-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_skill(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
        dir
    }

    fn custom_instance(
        id: &str,
        kind: HarnessKind,
        enabled: bool,
        config_dir: Option<&str>,
        env: &[(&str, &str)],
    ) -> HarnessInstanceConfig {
        HarnessInstanceConfig {
            id: id.to_string(),
            kind,
            name: id.to_string(),
            accent: kind.default_accent().to_string(),
            enabled,
            program: "/bin/true".to_string(),
            config_dir: config_dir.map(str::to_string),
            args: Vec::new(),
            env: env.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        }
    }

    #[test]
    fn links_into_shared_and_enabled_or_existing_instances_only() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");

        fs::create_dir_all(sys_dir.join("not-a-skill")).unwrap();
        fs::write(sys_dir.join("README.md"), "ignored").unwrap();
        let hidden = sys_dir.join(".hidden");
        fs::create_dir_all(&hidden).unwrap();
        fs::write(hidden.join("SKILL.md"), "ignored").unwrap();

        let sync = SkillsSync::new(sys_dir, home.clone(), xdg.clone());
        let instances = vec![factory::builtin_opencode(), factory::builtin_claude_code()];

        let warnings = sync.sync(&instances);
        assert!(warnings.is_empty(), "{warnings:?}");

        assert_eq!(fs::read_link(home.join(".agents/skills/crowbaros")).unwrap(), crowbaros);
        assert_eq!(fs::read_link(xdg.join("opencode/skills/crowbaros")).unwrap(), crowbaros);
        assert!(
            !home.join(".claude").exists(),
            "disabled claude-code with no existing ~/.claude must not create ~/.claude"
        );
        assert!(!home.join(".agents/skills/not-a-skill").exists());
        assert!(!home.join(".agents/skills/.hidden").exists());

        let mut claude_on = factory::builtin_claude_code();
        claude_on.enabled = true;
        let warnings = sync.sync(&[factory::builtin_opencode(), claude_on]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(fs::read_link(home.join(".claude/skills/crowbaros")).unwrap(), crowbaros);
    }

    #[test]
    fn links_into_isolated_multi_instance_and_env_config_dirs() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");

        let instances = vec![
            custom_instance(
                "claude-work",
                HarnessKind::ClaudeCode,
                true,
                Some("~/.config/crowbaros/harnesses/claude-work"),
                &[],
            ),
            custom_instance(
                "opencode-work",
                HarnessKind::OpenCode,
                true,
                None,
                &[(OPENCODE_CONFIG_DIR_ENV, "~/custom-oc")],
            ),
            custom_instance(
                "claude-env",
                HarnessKind::ClaudeCode,
                true,
                None,
                &[(CLAUDE_CONFIG_DIR_ENV, "~/custom-claude")],
            ),
            custom_instance("acp-custom", HarnessKind::Acp, true, Some("~/custom-acp"), &[]),
            custom_instance("acp-plain", HarnessKind::Acp, true, None, &[]),
        ];

        let sync = SkillsSync::new(sys_dir, home.clone(), xdg);
        let warnings = sync.sync(&instances);
        assert!(warnings.is_empty(), "{warnings:?}");

        for expected_dir in [
            home.join(".agents/skills"),
            home.join(".config/crowbaros/harnesses/claude-work/skills"),
            home.join("custom-oc/skills"),
            home.join("custom-claude/skills"),
            home.join("custom-acp/skills"),
        ] {
            assert_eq!(
                fs::read_link(expected_dir.join("crowbaros")).unwrap(),
                crowbaros,
                "missing symlink in {}",
                expected_dir.display()
            );
        }
    }

    #[test]
    fn user_owned_skill_always_wins_over_system_skill() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");
        let second = write_skill(&sys_dir, "crowbaros-extra");

        let agents_skills = home.join(".agents/skills");
        let user_dir = agents_skills.join("crowbaros");
        fs::create_dir_all(&user_dir).unwrap();
        fs::write(user_dir.join("SKILL.md"), "user copy").unwrap();

        let oc_skills = xdg.join("opencode/skills");
        fs::create_dir_all(&oc_skills).unwrap();
        let user_target = tmp.path().join("my-custom-skill");
        symlink(&user_target, oc_skills.join("crowbaros")).unwrap();

        let sync = SkillsSync::new(sys_dir, home.clone(), xdg);
        let warnings = sync.sync(&[factory::builtin_opencode()]);
        assert!(warnings.is_empty(), "{warnings:?}");

        assert!(
            !fs::symlink_metadata(&user_dir).unwrap().file_type().is_symlink(),
            "user directory must remain untouched"
        );
        assert_eq!(fs::read_to_string(user_dir.join("SKILL.md")).unwrap(), "user copy");
        assert_eq!(
            fs::read_link(oc_skills.join("crowbaros")).unwrap(),
            user_target,
            "user symlink (even dangling) must remain untouched"
        );
        assert_eq!(fs::read_link(agents_skills.join("crowbaros-extra")).unwrap(), second);
        assert_eq!(fs::read_link(oc_skills.join("crowbaros-extra")).unwrap(), second);
        let _ = crowbaros;
    }

    #[test]
    fn prunes_stale_system_symlinks_and_repairs_mismatched_system_targets() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");

        let agents_skills = home.join(".agents/skills");
        fs::create_dir_all(&agents_skills).unwrap();
        symlink(sys_dir.join("removed-skill"), agents_skills.join("removed-skill")).unwrap();
        symlink(sys_dir.join("old-target"), agents_skills.join("crowbaros")).unwrap();
        let user_ext = tmp.path().join("user-ext");
        symlink(&user_ext, agents_skills.join("user-skill")).unwrap();

        let sync = SkillsSync::new(sys_dir, home, xdg);
        let warnings = sync.sync(&[]);
        assert!(warnings.is_empty(), "{warnings:?}");

        assert!(fs::symlink_metadata(agents_skills.join("removed-skill")).is_err());
        assert_eq!(fs::read_link(agents_skills.join("crowbaros")).unwrap(), crowbaros);
        assert_eq!(fs::read_link(agents_skills.join("user-skill")).unwrap(), user_ext);
    }

    #[test]
    fn missing_system_skills_dir_is_a_quiet_noop() {
        let tmp = TempDir::new().unwrap();
        let sync = SkillsSync::new(
            tmp.path().join("absent"),
            tmp.path().join("home"),
            tmp.path().join("home/.config"),
        );
        let warnings = sync.sync(&[factory::builtin_opencode()]);
        assert!(warnings.is_empty());
        assert!(!tmp.path().join("home").exists());
    }

    #[test]
    fn disabled_instance_with_existing_config_still_prunes_stale_system_links() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");

        let claude_skills = home.join(".claude/skills");
        fs::create_dir_all(&claude_skills).unwrap();
        symlink(sys_dir.join("retired"), claude_skills.join("retired")).unwrap();

        let sync = SkillsSync::new(sys_dir, home, xdg);
        let warnings = sync.sync(&[factory::builtin_claude_code()]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(fs::symlink_metadata(claude_skills.join("retired")).is_err());
        assert_eq!(fs::read_link(claude_skills.join("crowbaros")).unwrap(), crowbaros);
    }
}
