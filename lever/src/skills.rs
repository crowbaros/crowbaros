//! Synchronizes read-only OS skills from [`SYSTEM_SKILLS_DIR`] into the
//! person's shared `~/.agents/skills` directory and every active or existing
//! configured harness instance's skills directory.
//!
//! A personal folder, file or symlink keeps its place. A personal entry in
//! the shared folder suppresses the matching system links in every harness.
//! A personal skill in a harness folder suppresses the shared system link
//! for that skill. Lever manages only direct links into [`SYSTEM_SKILLS_DIR`].

use crate::factory;
use crate::harness::{canonicalize_best_effort, instance_home_dir};
use crowbar_protocol::lever::{GuidanceSkill, HarnessInstanceConfig, SkillState};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

/// System directory where Base installs read-only CrowbarOS agent skills.
pub const SYSTEM_SKILLS_DIR: &str = "/usr/share/crowbaros/skills";

const SKILL_MANIFEST: &str = "SKILL.md";
const PRIVATE_DIR_MODE: u32 = 0o700;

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

        let shared_dir = self.home_dir.join(".agents").join("skills");
        let targets = self.harness_target_dirs(instances, &shared_dir);
        let mut shared_skills = system_skills.clone();
        shared_skills.retain(|name, source| {
            !targets.iter().any(|dir| {
                let entry = dir.join(name);
                let manifest = entry.join(SKILL_MANIFEST);
                is_user_override(&self.system_skills_dir, &entry)
                    && manifest.is_file()
                    && canonicalize_best_effort(&manifest) != canonicalize_best_effort(&source.join(SKILL_MANIFEST))
            })
        });
        sync_target_dir(
            &self.system_skills_dir,
            &shared_skills,
            &shared_dir,
            None,
            &mut warnings,
        );

        let mut harness_skills = system_skills;
        harness_skills.retain(|name, _| !is_user_override(&self.system_skills_dir, &shared_dir.join(name)));
        for target_dir in targets {
            sync_target_dir(
                &self.system_skills_dir,
                &harness_skills,
                &target_dir,
                Some(PRIVATE_DIR_MODE),
                &mut warnings,
            );
        }
        warnings
    }

    pub(crate) fn status(&self, instance: &HarnessInstanceConfig) -> Result<Vec<GuidanceSkill>, String> {
        let Some(folder) =
            (factory::describe(instance.kind).skills_dir)(instance, &self.home_dir, &self.xdg_config_dir)
        else {
            return Err(format!("Lever does not know where {} looks for skills.", instance.name));
        };
        let shipped = read_system_skills(&self.system_skills_dir)
            .map_err(|_| "Lever could not read the shipped skills.".to_owned())?
            .unwrap_or_default();
        let home = instance_home_dir(instance, &self.home_dir);
        let read = factory::describe(instance.kind).also_reads_skills;
        let folders: Vec<_> = read.iter().map(|shared| home.join(shared)).chain([folder]).collect();
        Ok(shipped
            .into_iter()
            .map(|(name, source)| {
                let entries: Vec<_> = folders.iter().map(|folder| folder.join(&name)).collect();
                let present = |entry: &&PathBuf| entry.join(SKILL_MANIFEST).is_file();
                let state = if entries
                    .iter()
                    .filter(present)
                    .any(|entry| is_user_override(&self.system_skills_dir, entry))
                {
                    SkillState::Personal
                } else if entries.iter().any(|entry| present(&entry)) {
                    SkillState::Available
                } else {
                    SkillState::Missing
                };
                GuidanceSkill {
                    description: description(&source.join(SKILL_MANIFEST)),
                    name,
                    state,
                }
            })
            .collect())
    }

    fn harness_target_dirs(&self, instances: &[HarnessInstanceConfig], shared_dir: &Path) -> BTreeSet<PathBuf> {
        let mut targets = BTreeSet::new();
        let shared = canonicalize_best_effort(shared_dir);
        for inst in instances {
            let Some(skills_dir) =
                (factory::describe(inst.kind).skills_dir)(inst, &self.home_dir, &self.xdg_config_dir)
            else {
                continue;
            };
            if !skills_dir.is_absolute() || canonicalize_best_effort(&skills_dir) == shared {
                continue;
            }
            let config_present = skills_dir.exists() || skills_dir.parent().is_some_and(Path::exists);
            if inst.enabled || config_present {
                targets.insert(skills_dir);
            }
        }
        targets
    }
}

/// Whether `prev` and `next` differ in any field that can change which skills
/// directories Lever synchronizes.
pub(crate) fn skill_targets_changed(prev: &[HarnessInstanceConfig], next: &[HarnessInstanceConfig]) -> bool {
    if prev.len() != next.len() {
        return true;
    }
    prev.iter().zip(next.iter()).any(|(a, b)| {
        a.id != b.id || a.kind != b.kind || a.enabled != b.enabled || a.config_dir != b.config_dir || a.env != b.env
    })
}

enum WorkerMsg {
    Sync(Vec<HarnessInstanceConfig>),
    #[cfg(any(test, feature = "test-support"))]
    Flush(mpsc::Sender<()>),
}

#[derive(Default)]
struct WarningState {
    active: BTreeSet<String>,
    pending: Vec<String>,
}

impl WarningState {
    fn record(&mut self, current: Vec<String>) {
        let next_active: BTreeSet<String> = current.into_iter().collect();
        for warning in &next_active {
            if !self.active.contains(warning) {
                self.pending.push(warning.clone());
            }
        }
        self.active = next_active;
    }

    fn drain_pending(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending)
    }
}

/// Off-loop worker that keeps OS-skill symlinks in sync without blocking
/// Lever's event loop on filesystem I/O, deduplicating repeated warnings.
pub(crate) struct SkillsSyncWorker {
    tx: Option<mpsc::Sender<WorkerMsg>>,
    warnings: Arc<Mutex<WarningState>>,
    fallback: SkillsSync,
}

impl SkillsSyncWorker {
    /// Performs an initial synchronous sync (before the event loop starts) and
    /// spawns the background worker thread for subsequent settings updates.
    pub(crate) fn start(sync: SkillsSync, initial_instances: &[HarnessInstanceConfig]) -> Self {
        let warnings = Arc::new(Mutex::new(WarningState::default()));
        let initial = sync.sync(initial_instances);
        if let Ok(mut guard) = warnings.lock() {
            guard.record(initial);
        }

        let (tx, rx) = mpsc::channel::<WorkerMsg>();
        let worker_sync = sync.clone();
        let worker_warnings = Arc::clone(&warnings);
        let spawned = thread::Builder::new()
            .name("lever-skills-sync".to_string())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    match msg {
                        WorkerMsg::Sync(mut latest) => {
                            #[cfg(any(test, feature = "test-support"))]
                            let mut flushers: Vec<mpsc::Sender<()>> = Vec::new();
                            while let Ok(next_msg) = rx.try_recv() {
                                match next_msg {
                                    WorkerMsg::Sync(newer) => latest = newer,
                                    #[cfg(any(test, feature = "test-support"))]
                                    WorkerMsg::Flush(done) => flushers.push(done),
                                }
                            }
                            let next_warnings = worker_sync.sync(&latest);
                            if let Ok(mut guard) = worker_warnings.lock() {
                                guard.record(next_warnings);
                            }
                            #[cfg(any(test, feature = "test-support"))]
                            for done in flushers {
                                let _ = done.send(());
                            }
                        }
                        #[cfg(any(test, feature = "test-support"))]
                        WorkerMsg::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });

        Self {
            tx: spawned.ok().map(|_| tx),
            warnings,
            fallback: sync,
        }
    }

    /// Queues a non-blocking OS-skill sync for `instances`.
    pub(crate) fn enqueue(&self, instances: Vec<HarnessInstanceConfig>) {
        if let Some(tx) = self.tx.as_ref()
            && tx.send(WorkerMsg::Sync(instances.clone())).is_ok()
        {
            return;
        }
        let next_warnings = self.fallback.sync(&instances);
        if let Ok(mut guard) = self.warnings.lock() {
            guard.record(next_warnings);
        }
    }

    pub(crate) fn targets(&self) -> &SkillsSync {
        &self.fallback
    }

    /// Returns warnings that appeared since the last drain.
    pub(crate) fn drain_new_warnings(&self) -> Vec<String> {
        match self.warnings.lock() {
            Ok(mut guard) => guard.drain_pending(),
            Err(_) => Vec::new(),
        }
    }

    /// Waits until every sync queued ahead of this call has completed.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn wait_idle(&self) {
        if let Some(tx) = self.tx.as_ref() {
            let (done_tx, done_rx) = mpsc::channel();
            if tx.send(WorkerMsg::Flush(done_tx)).is_ok() {
                let _ = done_rx.recv();
            }
        }
    }
}

fn description(manifest: &Path) -> String {
    let text = crowbar_fs::read_regular_prefix(manifest, 8 * 1024).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .find_map(|line| line.strip_prefix("description:"))
        .map_or_else(String::new, |text| text.trim().to_owned())
}

fn is_managed_system_link(system_skills_dir: &Path, link_target: &Path) -> bool {
    let Ok(rel) = link_target.strip_prefix(system_skills_dir) else {
        return false;
    };
    let mut components = rel.components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

fn is_user_override(system_skills_dir: &Path, entry_path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(entry_path) else {
        return false;
    };
    if !meta.file_type().is_symlink() {
        return true;
    }
    fs::read_link(entry_path).map_or(true, |target| !is_managed_system_link(system_skills_dir, &target))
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

fn create_target_dir(target_dir: &Path, mode: Option<u32>) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    if let Some(dir_mode) = mode {
        builder.mode(dir_mode);
    }
    builder.create(target_dir)
}

fn sync_target_dir(
    system_skills_dir: &Path,
    system_skills: &BTreeMap<String, PathBuf>,
    target_dir: &Path,
    create_mode: Option<u32>,
    warnings: &mut Vec<String>,
) {
    if system_skills.is_empty() && !target_dir.exists() {
        return;
    }
    if let Err(err) = create_target_dir(target_dir, create_mode) {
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
                if !is_managed_system_link(system_skills_dir, &link_target) {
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
    use std::os::unix::fs::PermissionsExt;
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
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        }
    }

    #[test]
    fn links_into_shared_and_enabled_or_existing_instances_with_private_harness_dirs() {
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
        assert_eq!(
            fs::metadata(xdg.join("opencode")).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(xdg.join("opencode/skills")).unwrap().permissions().mode() & 0o777,
            0o700
        );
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
        assert_eq!(
            fs::metadata(home.join(".claude")).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn env_overrides_win_over_config_dir_and_acp_and_relative_paths_are_skipped() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");

        let alt_home = tmp.path().join("alt-home");
        let alt_home_str = alt_home.to_string_lossy().into_owned();
        let instances = vec![
            custom_instance(
                "claude-work",
                HarnessKind::ClaudeCode,
                true,
                Some("~/.config/crowbaros/harnesses/claude-work"),
                &[],
            ),
            custom_instance(
                "claude-home",
                HarnessKind::ClaudeCode,
                true,
                None,
                &[("HOME", alt_home_str.as_str())],
            ),
            custom_instance(
                "opencode-home",
                HarnessKind::OpenCode,
                true,
                None,
                &[("HOME", alt_home_str.as_str())],
            ),
            custom_instance(
                "claude-both",
                HarnessKind::ClaudeCode,
                true,
                Some("~/.config/crowbaros/harnesses/claude-both"),
                &[(CLAUDE_CONFIG_DIR_ENV, "~/env-wins-claude")],
            ),
            custom_instance(
                "opencode-both",
                HarnessKind::OpenCode,
                true,
                Some("~/.config/crowbaros/harnesses/opencode-both"),
                &[(OPENCODE_CONFIG_DIR_ENV, "~/env-wins-opencode")],
            ),
            custom_instance(
                "opencode-xdg",
                HarnessKind::OpenCode,
                true,
                None,
                &[("XDG_CONFIG_HOME", "~/custom-xdg")],
            ),
            custom_instance("claude-rel", HarnessKind::ClaudeCode, true, Some("relative/dir"), &[]),
            custom_instance("acp-custom", HarnessKind::Acp, true, Some("~/custom-acp"), &[]),
        ];

        let sync = SkillsSync::new(sys_dir, home.clone(), xdg);
        let warnings = sync.sync(&instances);
        assert!(warnings.is_empty(), "{warnings:?}");

        for expected_dir in [
            home.join(".agents/skills"),
            home.join(".config/crowbaros/harnesses/claude-work/skills"),
            alt_home.join(".claude/skills"),
            alt_home.join(".config/opencode/skills"),
            home.join("env-wins-claude/skills"),
            home.join("env-wins-opencode/skills"),
            home.join("custom-xdg/opencode/skills"),
        ] {
            assert_eq!(
                fs::read_link(expected_dir.join("crowbaros")).unwrap(),
                crowbaros,
                "missing symlink in {}",
                expected_dir.display()
            );
        }

        assert!(
            !home.join(".config/crowbaros/harnesses/claude-both").exists(),
            "CLAUDE_CONFIG_DIR in env must win over config_dir"
        );
        assert!(
            !home.join(".config/crowbaros/harnesses/opencode-both").exists(),
            "OPENCODE_CONFIG_DIR in env must win over config_dir"
        );
        assert!(
            !home.join("custom-acp").exists(),
            "generic ACP instances must not create a skills directory"
        );
    }

    #[test]
    fn a_personal_council_in_codex_does_not_compete_with_a_shared_system_copy() {
        let tmp = TempDir::new().unwrap();
        let system = tmp.path().join("system");
        let home = tmp.path().join("home");
        let council = write_skill(&system, "council");
        let guide = write_skill(&system, "crowbaros");
        let sync = SkillsSync::new(system, home.clone(), home.join(".config"));
        let mut codex = factory::builtin_codex();
        codex.enabled = true;
        let local = codex.codex_home(&home).join("skills/council");
        let shared = home.join(".agents/skills/council");
        let other = home.join(".config/opencode/skills/council");
        let instances = [codex, factory::builtin_opencode()];
        assert!(sync.sync(&instances).is_empty());
        assert_eq!(fs::read_link(&shared).unwrap(), council);
        assert_eq!(fs::read_link(&local).unwrap(), council);

        fs::remove_file(&local).unwrap();
        let personal = write_skill(tmp.path(), "council");
        symlink(&personal, &local).unwrap();
        for _ in 0..2 {
            assert!(sync.sync(&instances).is_empty());
            assert_eq!(fs::read_link(&local).unwrap(), personal);
            assert!(fs::symlink_metadata(&shared).is_err());
            assert_eq!(fs::read_link(&other).unwrap(), council);
            assert_eq!(fs::read_link(home.join(".agents/skills/crowbaros")).unwrap(), guide);
        }

        fs::remove_file(&local).unwrap();
        assert!(sync.sync(&instances).is_empty());
        assert_eq!(fs::read_link(&shared).unwrap(), council);
        assert_eq!(fs::read_link(&local).unwrap(), council);

        fs::remove_file(&shared).unwrap();
        symlink(&personal, &shared).unwrap();
        assert!(sync.sync(&instances).is_empty());
        assert_eq!(fs::read_link(&shared).unwrap(), personal);
        for path in [local, other] {
            assert!(fs::symlink_metadata(path).is_err());
        }
    }

    #[test]
    fn a_harness_link_to_the_shared_council_keeps_its_target_on_every_sync() {
        let tmp = TempDir::new().unwrap();
        let system = tmp.path().join("system");
        let home = tmp.path().join("home");
        let council = write_skill(&system, "council");
        let sync = SkillsSync::new(system, home.clone(), home.join(".config"));
        let local = home.join(".codex/skills");
        let shared = home.join(".agents/skills/council");
        fs::create_dir_all(&local).unwrap();
        symlink(&shared, local.join("council")).unwrap();
        for _ in 0..3 {
            assert!(sync.sync(&[factory::builtin_codex()]).is_empty());
            assert_eq!(fs::read_link(local.join("council")).unwrap(), shared);
            assert_eq!(fs::read_link(&shared).unwrap(), council);
        }
    }

    #[test]
    fn another_harness_linked_to_shared_skills_cannot_reinstate_a_duplicate() {
        let tmp = TempDir::new().unwrap();
        let system = tmp.path().join("system");
        let home = tmp.path().join("home");
        write_skill(&system, "council");
        write_skill(&system, "crowbaros");
        let xdg = home.join(".config");
        let sync = SkillsSync::new(system, home.clone(), xdg.clone());
        let shared = home.join(".agents/skills");
        write_skill(&home.join(".codex/skills"), "council");
        fs::create_dir_all(xdg.join("opencode")).unwrap();
        symlink(&shared, xdg.join("opencode/skills")).unwrap();
        assert!(
            sync.sync(&[factory::builtin_codex(), factory::builtin_opencode()])
                .is_empty()
        );
        assert!(fs::symlink_metadata(shared.join("council")).is_err());
    }

    #[test]
    fn shared_override_in_agents_skills_prevents_harness_shadowing_and_user_skills_win() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");
        let second = write_skill(&sys_dir, "crowbaros-extra");

        let sync = SkillsSync::new(sys_dir.clone(), home.clone(), xdg.clone());
        let instances = vec![factory::builtin_opencode()];
        assert!(sync.sync(&instances).is_empty());
        assert_eq!(fs::read_link(xdg.join("opencode/skills/crowbaros")).unwrap(), crowbaros);

        let agents_skills = home.join(".agents/skills");
        fs::remove_file(agents_skills.join("crowbaros")).unwrap();
        let user_dir = agents_skills.join("crowbaros");
        fs::create_dir_all(&user_dir).unwrap();
        fs::write(user_dir.join("SKILL.md"), "user copy").unwrap();

        let oc_skills = xdg.join("opencode/skills");
        let user_target = tmp.path().join("my-custom-extra");
        fs::remove_file(oc_skills.join("crowbaros-extra")).unwrap();
        symlink(&user_target, oc_skills.join("crowbaros-extra")).unwrap();

        assert!(sync.sync(&instances).is_empty());

        assert!(
            !fs::symlink_metadata(&user_dir).unwrap().file_type().is_symlink(),
            "user directory in ~/.agents/skills must remain untouched"
        );
        assert_eq!(fs::read_to_string(user_dir.join("SKILL.md")).unwrap(), "user copy");
        assert!(
            fs::symlink_metadata(oc_skills.join("crowbaros")).is_err(),
            "managed OS symlink in OpenCode skills must be pruned when ~/.agents/skills/crowbaros is user-owned"
        );
        assert_eq!(
            fs::read_link(oc_skills.join("crowbaros-extra")).unwrap(),
            user_target,
            "user symlink in OpenCode skills must remain untouched"
        );
        assert_eq!(fs::read_link(agents_skills.join("crowbaros-extra")).unwrap(), second);

        fs::remove_dir_all(&user_dir).unwrap();
        assert!(sync.sync(&instances).is_empty());
        assert_eq!(fs::read_link(agents_skills.join("crowbaros")).unwrap(), crowbaros);
        assert_eq!(fs::read_link(oc_skills.join("crowbaros")).unwrap(), crowbaros);
    }

    #[test]
    fn prunes_stale_system_symlinks_without_touching_traversal_or_user_links() {
        let tmp = TempDir::new().unwrap();
        let sys_dir = tmp.path().join("system-skills");
        let home = tmp.path().join("home");
        let xdg = home.join(".config");
        let crowbaros = write_skill(&sys_dir, "crowbaros");

        let agents_skills = home.join(".agents/skills");
        fs::create_dir_all(&agents_skills).unwrap();
        symlink(sys_dir.join("removed-skill"), agents_skills.join("removed-skill")).unwrap();
        symlink(sys_dir.join("old-target"), agents_skills.join("crowbaros")).unwrap();
        let traversal = sys_dir.join("..").join("outside-skill");
        symlink(&traversal, agents_skills.join("escaped-skill")).unwrap();
        let user_ext = tmp.path().join("user-ext");
        symlink(&user_ext, agents_skills.join("user-skill")).unwrap();

        let sync = SkillsSync::new(sys_dir, home, xdg);
        let warnings = sync.sync(&[]);
        assert!(warnings.is_empty(), "{warnings:?}");

        assert!(fs::symlink_metadata(agents_skills.join("removed-skill")).is_err());
        assert_eq!(fs::read_link(agents_skills.join("crowbaros")).unwrap(), crowbaros);
        assert_eq!(
            fs::read_link(agents_skills.join("escaped-skill")).unwrap(),
            traversal,
            "parent-traversal link must never be treated as a managed system link"
        );
        assert_eq!(fs::read_link(agents_skills.join("user-skill")).unwrap(), user_ext);
    }

    #[test]
    fn a_skill_counts_only_in_a_folder_its_harness_was_seen_to_read() {
        let tmp = TempDir::new().unwrap();
        let shipped = tmp.path().join("system-skills");
        write_skill(&shipped, "council");
        let folders = [
            ".agents/skills",
            ".claude/skills",
            ".codex/skills",
            ".config/opencode/skills",
        ];
        for (instance, reads) in [
            (factory::builtin_codex(), &[folders[0], folders[2]][..]),
            (factory::builtin_opencode(), &[folders[0], folders[1], folders[3]]),
            (factory::builtin_claude_code(), &[folders[1]]),
        ] {
            for folder in folders {
                for own_home in [false, true] {
                    let mut instance = instance.clone();
                    let case = format!("{} {folder} {own_home}", instance.id);
                    let levers = tmp.path().join(case.replace('/', "-"));
                    let mut home = levers.clone();
                    if own_home {
                        home.push("own");
                        instance.env.insert("HOME".into(), home.display().to_string());
                        for folder in folders {
                            write_skill(&levers.join(folder), "council");
                        }
                    }
                    write_skill(&home.join(folder), "council");
                    let sync = SkillsSync::new(shipped.clone(), levers.clone(), levers.join(".config"));
                    let expected = if reads.contains(&folder) {
                        SkillState::Personal
                    } else {
                        SkillState::Missing
                    };
                    assert_eq!(sync.status(&instance).unwrap()[0].state, expected, "{case}");
                }
            }
        }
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

    #[test]
    fn warning_state_deduplicates_unchanged_warnings_and_re_emits_after_recovery() {
        let mut state = WarningState::default();
        state.record(vec!["err-a".into()]);
        assert_eq!(state.drain_pending(), vec!["err-a".to_string()]);
        state.record(vec!["err-a".into()]);
        assert!(state.drain_pending().is_empty());
        state.record(Vec::new());
        assert!(state.drain_pending().is_empty());
        state.record(vec!["err-a".into()]);
        assert_eq!(state.drain_pending(), vec!["err-a".to_string()]);
    }

    #[test]
    fn skill_targets_changed_ignores_non_path_fields() {
        let a = factory::builtin_opencode();
        let mut b = a.clone();
        b.name = "Renamed".into();
        b.free_hosted_models = true;
        b.args = vec!["acp".into(), "--debug".into()];
        assert!(!skill_targets_changed(std::slice::from_ref(&a), &[b]));

        let mut c = a.clone();
        c.config_dir = Some("~/custom".into());
        assert!(skill_targets_changed(&[a], &[c]));
    }
}
