//! Which kernel the system root boots. Base's boot menu names one kernel, and
//! a package update leaves the kernels it replaces in `/boot`. The menu moves
//! to the newest kernel there only once that kernel can boot the desktop: its
//! initramfs is built and, where NVIDIA's driver is installed, so is its
//! module. xbps reports success when DKMS fails, so this is what tells the
//! person. Void runs it as a kernel hook after DKMS and dracut, and the root
//! helper runs it after every software act.

use crate::snapshots::boot_version;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

/// The boot menu, relative to the system root.
const MENU: &str = "boot/grub/crowbar-system.cfg";
/// Where DKMS keeps NVIDIA's module and its build logs, relative to the
/// system root.
const NVIDIA_DKMS: &str = "var/lib/dkms/nvidia";
/// Where `nvidia-dkms` puts the module's source, relative to the system
/// root, as `nvidia-<version>`. An update unpacks the new source before
/// any package's hooks run, and DKMS registers it only later.
const KERNEL_SOURCES: &str = "usr/src";
/// NVIDIA's kernel modules. Fulcrum needs the first three.
const NVIDIA_MODULES: [&str; 4] = ["nvidia", "nvidia-modeset", "nvidia-drm", "nvidia-uvm"];

/// What the boot menu holds after [`settle`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Settled {
    /// The root has no Base boot menu: an image still being built.
    NoMenu,
    /// The menu's kernel is the newest, and it is ready.
    Boots(String),
    /// The menu moved from one kernel to a newer one that is ready, with a
    /// still newer kernel it holds back, if any, and what that one lacks.
    Moved {
        from: String,
        to: String,
        held: Option<(String, Vec<String>)>,
    },
    /// A newer kernel is not ready, so the menu keeps the ready kernel it had.
    Held {
        boots: String,
        newer: String,
        lacks: Vec<String>,
    },
    /// The menu's own kernel is not ready, and no newer one is.
    Unready {
        boots: String,
        lacks: Vec<String>,
        newer: Option<(String, Vec<String>)>,
    },
}

impl Settled {
    /// What the person is told: a line for a kernel the next boot moves to
    /// or one it holds back, and an error when the next boot lacks
    /// something it needs.
    pub(crate) fn outcome(&self) -> Result<Option<String>, String> {
        match self {
            Self::NoMenu | Self::Boots(_) => Ok(None),
            Self::Moved { from, to, held } => {
                let moved = format!("The next boot uses kernel {to}, in place of {from}.");
                Ok(Some(match held {
                    Some((newer, lacks)) => format!("{moved} {}", held_line(newer, lacks, to)),
                    None => moved,
                }))
            }
            Self::Held { boots, newer, lacks } => Ok(Some(held_line(newer, lacks, boots))),
            Self::Unready { boots, lacks, newer } => {
                let newer = newer.as_ref().map_or(String::new(), |(newer, lacks)| {
                    format!(" Kernel {newer} lacks {} too.", lacks.join(", "))
                });
                let all: Vec<String> = lacks.iter().chain(self.newer_lacks()).cloned().collect();
                Err(format!(
                    "Kernel {boots}, the one the machine boots, lacks {}.{newer}{}",
                    lacks.join(", "),
                    build_log_hint(&all)
                ))
            }
        }
    }

    fn newer_lacks(&self) -> &[String] {
        match self {
            Self::Unready {
                newer: Some((_, lacks)),
                ..
            } => lacks,
            _ => &[],
        }
    }
}

fn held_line(newer: &str, lacks: &[String], boots: &str) -> String {
    format!(
        "Kernel {newer} lacks {}, so the machine boots kernel {boots}.{}",
        lacks.join(", "),
        build_log_hint(lacks)
    )
}

/// Whether a newer kernel is held back.
fn holds_back(settled: &Settled) -> bool {
    matches!(settled, Settled::Held { .. } | Settled::Moved { held: Some(_), .. })
}

fn build_log_hint(lacks: &[String]) -> String {
    if lacks.iter().any(|lack| lack.contains("NVIDIA")) {
        format!(" NVIDIA's module is not built for it yet; if DKMS failed, its make.log is under /{NVIDIA_DKMS}.")
    } else {
        String::new()
    }
}

/// Moves the boot menu in `root` to the newest kernel in its `/boot` that is
/// ready and newer than the one it boots, and says what the menu boots.
pub(crate) fn settle(root: &Path) -> io::Result<Settled> {
    let menu_path = root.join(MENU);
    let menu = match fs::read_to_string(&menu_path) {
        Ok(menu) => menu,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settled::NoMenu),
        Err(e) => return Err(e),
    };
    let boots = boot_version(&menu)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", menu_path.display())))?
        .to_string();
    let nvidia = nvidia_installed(root, &boots)?;
    let boots_lacks = lacks(root, &boots, nvidia)?;
    let newer = newer_kernels(root, &boots)?;
    let mut newest_lacks = None;
    for kernel in newer {
        let kernel_lacks = lacks(root, &kernel, nvidia)?;
        if kernel_lacks.is_empty() {
            write_menu(&menu_path, &menu, &boots, &kernel)?;
            return Ok(Settled::Moved {
                from: boots,
                to: kernel,
                held: newest_lacks,
            });
        }
        newest_lacks.get_or_insert((kernel, kernel_lacks));
    }
    Ok(match (newest_lacks, boots_lacks.is_empty()) {
        (None, true) => Settled::Boots(boots),
        (Some((newer, lacks)), true) => Settled::Held { boots, newer, lacks },
        (newer, false) => Settled::Unready {
            boots,
            lacks: boots_lacks,
            newer,
        },
    })
}

pub(crate) fn boots(root: &Path) -> io::Result<Option<(String, Vec<String>)>> {
    let menu = match fs::read_to_string(root.join(MENU)) {
        Ok(menu) => menu,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let boots = boot_version(&menu)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?
        .to_string();
    let lacks = lacks(root, &boots, nvidia_installed(root, &boots)?)?;
    Ok(Some((boots, lacks)))
}

/// Replaces the menu at `path` with `menu` booting kernel `newer` in place
/// of `boots`, checked before it is written, through a file of its own.
fn write_menu(path: &Path, menu: &str, boots: &str, newer: &str) -> io::Result<()> {
    let moved = menu
        .replace(&format!("vmlinuz-{boots} "), &format!("vmlinuz-{newer} "))
        .replace(&format!("initramfs-{boots}.img"), &format!("initramfs-{newer}.img"))
        .replace(&format!("kernel {boots})"), &format!("kernel {newer})"));
    if boot_version(&moved).ok() != Some(newer) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: the menu could not be moved to kernel {newer}", path.display()),
        ));
    }
    let staged = path.with_extension(format!("cfg.{}.new", std::process::id()));
    let written = fs::write(&staged, moved)
        .and_then(|()| fs::File::open(&staged)?.sync_all())
        .and_then(|()| fs::rename(&staged, path));
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written?;
    match path.parent() {
        Some(dir) => fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

/// Whether NVIDIA's driver is installed in `root`: DKMS holds its module,
/// `nvidia-dkms`'s source is there, or kernel `boots` has its module.
fn nvidia_installed(root: &Path, boots: &str) -> io::Result<bool> {
    if root.join(NVIDIA_DKMS).is_dir() {
        return Ok(true);
    }
    match fs::read_dir(root.join(KERNEL_SOURCES)) {
        Ok(sources) => {
            for source in sources {
                if source?
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("nvidia-"))
                {
                    return Ok(true);
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(modules(root, boots)?
        .iter()
        .any(|name| NVIDIA_MODULES.contains(&name.as_str())))
}

/// The names of the modules kernel `version` in `root` lists in its
/// `modules.dep` whose files are there.
fn modules(root: &Path, version: &str) -> io::Result<Vec<String>> {
    let dir = root.join(format!("usr/lib/modules/{version}"));
    let listed = match fs::read_to_string(dir.join("modules.dep")) {
        Ok(listed) => listed,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(listed
        .lines()
        .filter_map(|line| line.split(':').next())
        .filter(|path| match path.strip_prefix('/') {
            Some(absolute) => root.join(absolute).is_file(),
            None => dir.join(path).is_file(),
        })
        .filter_map(|path| path.rsplit('/').next()?.split(".ko").next())
        .map(str::to_string)
        .collect())
}

/// What kernel `version` in `root` lacks to boot the desktop, with NVIDIA's
/// module asked for where `nvidia` says its driver is installed.
fn lacks(root: &Path, version: &str, nvidia: bool) -> io::Result<Vec<String>> {
    let mut lacks = Vec::new();
    if !root.join(format!("boot/vmlinuz-{version}")).is_file() {
        lacks.push("its kernel image".to_string());
    }
    if !root.join(format!("boot/initramfs-{version}.img")).is_file() {
        lacks.push("its initramfs".to_string());
    }
    if nvidia {
        let names = modules(root, version)?;
        let missing: Vec<&str> = NVIDIA_MODULES
            .into_iter()
            .filter(|module| !names.iter().any(|name| name == module))
            .collect();
        match missing.as_slice() {
            [] => {}
            [one] => lacks.push(format!("NVIDIA's {one} module")),
            many => lacks.push(format!("NVIDIA's {} modules", many.join(", "))),
        }
    }
    Ok(lacks)
}

/// The kernels in `root`'s `/boot`, by their images, newer than kernel
/// `boots`, newest first, among the names Void gives its kernels.
fn newer_kernels(root: &Path, boots: &str) -> io::Result<Vec<String>> {
    let Some(boots) = kernel_version(boots) else {
        return Ok(Vec::new());
    };
    let mut newer: Vec<_> = kernels_in(root)?
        .into_iter()
        .filter_map(|version| Some((kernel_version(&version)?, version)))
        .filter(|(parsed, _)| *parsed > boots)
        .collect();
    newer.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(newer.into_iter().map(|(_, version)| version).collect())
}

fn kernels_in(root: &Path) -> io::Result<Vec<String>> {
    let mut versions = Vec::new();
    for entry in fs::read_dir(root.join("boot"))? {
        let name = entry?.file_name();
        versions.extend(
            name.to_str()
                .and_then(|name| name.strip_prefix("vmlinuz-"))
                .map(str::to_string),
        );
    }
    Ok(versions)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Kernels {
    pub(crate) old: Vec<String>,
    pub(crate) stay: BTreeSet<String>,
}

pub(crate) fn kernels(root: &Path) -> io::Result<Kernels> {
    let there = kernels_in(root)?;
    let running = fs::read_to_string(root.join("proc/sys/kernel/osrelease"))?;
    let running = running.trim();
    let old = match boots(root)? {
        Some((menus, menus_lacks)) if menus_lacks.is_empty() => {
            let nvidia = nvidia_installed(root, &menus)?;
            old_among(&there, running, &menus, &|version| {
                Ok(lacks(root, version, nvidia)?.is_empty())
            })?
        }
        _ => Vec::new(),
    };
    let stay = there
        .into_iter()
        .chain([running.to_string()])
        .filter(|version| !old.contains(version))
        .collect();
    Ok(Kernels { old, stay })
}

fn old_among(
    there: &[String],
    running: &str,
    menus: &str,
    can_boot: &dyn Fn(&str) -> io::Result<bool>,
) -> io::Result<Vec<String>> {
    let Some(running) = kernel_version(running) else {
        return Ok(Vec::new());
    };
    let mut older: Vec<_> = there
        .iter()
        .filter_map(|version| Some((kernel_version(version)?, version)))
        .filter(|(parsed, _)| *parsed < running)
        .collect();
    older.sort();
    let mut falls_back_to = older.last().map(|(_, version)| *version);
    for (_, version) in older.iter().rev() {
        if can_boot(version)? {
            falls_back_to = Some(version);
            break;
        }
    }
    Ok(older
        .into_iter()
        .map(|(_, version)| version)
        .filter(|version| *version != menus && Some(*version) != falls_back_to)
        .cloned()
        .collect())
}

/// A Void kernel version, `6.18.10_1`, as its release's numbers and its
/// package revision, so `6.18_1` comes before `6.18.1_1` and `6.18.9_1`
/// before `6.18.10_1`. Nothing for a name of another form.
fn kernel_version(version: &str) -> Option<(Vec<u64>, u64)> {
    let (release, revision) = version.rsplit_once('_')?;
    let numbers = release
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some((numbers, revision.parse().ok()?))
}

/// Settles the boot menu in `root` after a software act, writing what the
/// next boot uses, or a newer kernel it holds back, through `on_output`.
/// Fails when the next boot lacks something it needs, and, where
/// `held_fails`, when a newer kernel is held back.
pub(crate) fn after_packages(root: &Path, held_fails: bool, on_output: &mut dyn FnMut(&str)) -> Result<(), String> {
    let settled = settle(root).map_err(|e| format!("The boot menu could not be settled: {e}"))?;
    match settled.outcome()? {
        Some(line) if held_fails && holds_back(&settled) => Err(line),
        Some(line) => {
            on_output(&format!("{line}\n"));
            Ok(())
        }
        None => Ok(()),
    }
}

/// Settles the boot menu as Void's kernel hook, which runs before an
/// update's new NVIDIA driver is built: a kernel that is not ready is only
/// noted, with how to check again once the update is done.
fn as_hook(root: &Path, on_output: &mut dyn FnMut(&str)) -> Result<(), String> {
    let settled = settle(root).map_err(|e| format!("The boot menu could not be settled: {e}"))?;
    if let Settled::Moved { from, to, .. } = &settled {
        on_output(&format!("The next boot uses kernel {to}, in place of {from}.\n"));
    }
    if holds_back(&settled) || matches!(settled, Settled::Unready { .. }) {
        on_output(&format!("{HOOK_NOTE}\n"));
    }
    Ok(())
}

/// Settles the boot menu of the root named by the last argument, `/` by
/// default, and prints what it boots. Fails when the next boot lacks
/// something it needs. `--hook` runs it as Void's kernel hook.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
    let (hook, root) = match args {
        [] => (false, "/"),
        [flag] if flag == "--hook" => (true, "/"),
        [flag, root] if flag == "--hook" && !root.starts_with('-') => (true, root.as_str()),
        [root] if !root.starts_with('-') => (false, root.as_str()),
        _ => return Err("usage: crowbar-boot-kernel [--hook] [ROOT]".into()),
    };
    let mut print = |line: &str| print!("{line}");
    if hook {
        as_hook(Path::new(root), &mut print)
    } else {
        after_packages(Path::new(root), false, &mut print)
    }
}

/// What the kernel hook says when a kernel is not ready while an update
/// is still under way.
const HOOK_NOTE: &str = "The boot menu moves to a newer kernel only once the update has built what it needs. After an update from a terminal, run sudo crowbar-boot-kernel before restarting.";

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tempfile::TempDir;

    const MENU_TEXT: &str = "menuentry \"CrowbarOS base (Void Linux, kernel 6.18.9_1)\" {\n    linux $crowbar_path/boot/vmlinuz-6.18.9_1 root=LABEL=crowbaros-root rw nvidia-drm.modeset=1\n    initrd $crowbar_path/boot/initramfs-6.18.9_1.img\n}\n";

    struct Root(TempDir);

    impl Root {
        fn with_menu() -> Self {
            let root = Self(TempDir::new().unwrap());
            fs::create_dir_all(root.path("boot/grub")).unwrap();
            fs::write(root.path(MENU), MENU_TEXT).unwrap();
            root
        }

        fn path(&self, relative: &str) -> std::path::PathBuf {
            self.0.path().join(relative)
        }

        fn nvidia(self) -> Self {
            fs::create_dir_all(self.path(NVIDIA_DKMS)).unwrap();
            self
        }

        fn kernel(self, version: &str, modules: &[&str]) -> Self {
            fs::write(self.path(&format!("boot/vmlinuz-{version}")), "kernel").unwrap();
            fs::write(self.path(&format!("boot/initramfs-{version}.img")), "initramfs").unwrap();
            let dir = self.path(&format!("usr/lib/modules/{version}"));
            fs::create_dir_all(&dir).unwrap();
            fs::create_dir_all(dir.join("updates/dkms")).unwrap();
            for name in modules {
                fs::write(dir.join(format!("updates/dkms/{name}.ko.zst")), "module").unwrap();
            }
            let listed: String = modules
                .iter()
                .map(|name| format!("updates/dkms/{name}.ko.zst: kernel/drivers/base.ko.zst\n"))
                .collect();
            fs::write(dir.join("modules.dep"), listed).unwrap();
            self
        }

        fn menu(&self) -> String {
            fs::read_to_string(self.path(MENU)).unwrap()
        }

        fn settle(&self) -> Settled {
            settle(self.0.path()).unwrap()
        }
    }

    #[test]
    fn a_newer_kernel_with_nvidias_module_becomes_the_one_the_machine_boots() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &NVIDIA_MODULES);
        assert_eq!(
            root.settle(),
            Settled::Moved {
                from: "6.18.9_1".into(),
                to: "6.18.10_1".into(),
                held: None,
            }
        );
        assert_eq!(root.menu(), MENU_TEXT.replace("6.18.9_1", "6.18.10_1"));
        assert_eq!(fs::read_dir(root.path("boot/grub")).unwrap().count(), 1);
        assert_eq!(root.settle(), Settled::Boots("6.18.10_1".into()));
    }

    #[test]
    fn a_newer_kernel_whose_nvidia_build_failed_is_held_back_with_a_warning() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &["nvidia", "nvidia-uvm"]);
        let settled = root.settle();
        assert_eq!(
            settled,
            Settled::Held {
                boots: "6.18.9_1".into(),
                newer: "6.18.10_1".into(),
                lacks: vec!["NVIDIA's nvidia-modeset, nvidia-drm modules".into()],
            }
        );
        assert_eq!(root.menu(), MENU_TEXT);
        let warning = settled.outcome().unwrap().unwrap();
        assert!(warning.contains("the machine boots kernel 6.18.9_1"), "{warning}");
        assert!(warning.contains("/var/lib/dkms/nvidia"), "{warning}");
    }

    #[test]
    fn mid_update_with_dkms_between_driver_versions_the_drivers_source_still_asks_for_the_module() {
        let root = Root::with_menu().kernel("6.18.9_1", &[]).kernel("6.18.10_1", &[]);
        fs::create_dir_all(root.path("usr/src/nvidia-620.85.02")).unwrap();
        assert!(matches!(root.settle(), Settled::Unready { .. }));
        assert_eq!(root.menu(), MENU_TEXT);
    }

    #[test]
    fn a_booted_kernel_with_nvidias_module_asks_for_it_in_the_next_one() {
        let root = Root::with_menu()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &[]);
        assert!(matches!(root.settle(), Settled::Held { .. }));
        assert_eq!(root.menu(), MENU_TEXT);
    }

    #[test]
    fn a_newer_kernel_without_its_initramfs_is_not_booted() {
        let root = Root::with_menu().kernel("6.18.9_1", &[]).kernel("6.19.1_1", &[]);
        fs::remove_file(root.path("boot/initramfs-6.19.1_1.img")).unwrap();
        assert_eq!(
            root.settle(),
            Settled::Held {
                boots: "6.18.9_1".into(),
                newer: "6.19.1_1".into(),
                lacks: vec!["its initramfs".into()],
            }
        );
    }

    #[test]
    fn without_nvidias_driver_installed_its_module_is_not_needed() {
        let root = Root::with_menu().kernel("6.18.9_1", &[]).kernel("6.18.10_1", &[]);
        assert!(matches!(root.settle(), Settled::Moved { .. }));
    }

    #[test]
    fn a_booted_kernel_that_lost_nvidias_module_is_an_error() {
        let root = Root::with_menu().nvidia().kernel("6.18.9_1", &["nvidia"]);
        let message = root.settle().outcome().unwrap_err();
        assert!(
            message.starts_with("Kernel 6.18.9_1, the one the machine boots, lacks NVIDIA's nvidia-modeset, nvidia-drm, nvidia-uvm modules."),
            "{message}"
        );
    }

    #[test]
    fn when_neither_kernel_is_ready_the_error_names_both() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &[])
            .kernel("6.18.10_1", &["nvidia"]);
        assert_eq!(root.menu(), MENU_TEXT);
        let message = root.settle().outcome().unwrap_err();
        assert!(
            message.contains("Kernel 6.18.9_1, the one the machine boots, lacks"),
            "{message}"
        );
        assert!(message.contains("Kernel 6.18.10_1 lacks"), "{message}");
        assert!(!message.contains("so the machine boots"), "{message}");
    }

    #[test]
    fn the_kernel_the_machine_boots_is_ready_and_newest() {
        let root = Root::with_menu().nvidia().kernel("6.18.9_1", &NVIDIA_MODULES);
        assert_eq!(root.settle(), Settled::Boots("6.18.9_1".into()));
        assert_eq!(root.settle().outcome(), Ok(None));
    }

    #[test]
    fn an_image_still_being_built_has_no_menu_to_settle() {
        let root = Root(TempDir::new().unwrap());
        assert_eq!(root.settle(), Settled::NoMenu);
    }

    #[test]
    fn a_menu_that_cannot_be_moved_is_left_as_it_was() {
        let root = Root::with_menu().kernel("6.18.9_1", &[]).kernel("6.18.10_1", &[]);
        let odd = MENU_TEXT.replace("vmlinuz-6.18.9_1 root", "vmlinuz-6.18.9_1\troot");
        fs::write(root.path(MENU), &odd).unwrap();
        assert!(settle(root.0.path()).is_err());
        assert_eq!(root.menu(), odd);
        assert_eq!(fs::read_dir(root.path("boot/grub")).unwrap().count(), 1);
    }

    #[test]
    fn a_software_act_says_which_kernel_the_next_boot_uses_or_holds_back() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &NVIDIA_MODULES);
        let mut said = String::new();
        after_packages(root.0.path(), false, &mut |text| said.push_str(text)).unwrap();
        assert_eq!(said, "The next boot uses kernel 6.18.10_1, in place of 6.18.9_1.\n");

        let root = root.kernel("6.18.11_1", &[]);
        let mut said = String::new();
        after_packages(root.0.path(), false, &mut |text| said.push_str(text)).unwrap();
        assert!(said.starts_with("Kernel 6.18.11_1 lacks NVIDIA's"), "{said}");

        let held = after_packages(root.0.path(), true, &mut |_| {}).unwrap_err();
        assert!(held.contains("the machine boots kernel 6.18.10_1"), "{held}");

        fs::write(root.path("usr/lib/modules/6.18.10_1/modules.dep"), "").unwrap();
        assert!(after_packages(root.0.path(), false, &mut |_| {}).is_err());
    }

    #[test]
    fn a_module_the_index_lists_but_whose_file_is_gone_is_not_there() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &NVIDIA_MODULES);
        fs::remove_file(root.path("usr/lib/modules/6.18.10_1/updates/dkms/nvidia-drm.ko.zst")).unwrap();
        assert!(matches!(root.settle(), Settled::Held { .. }));
        assert_eq!(root.menu(), MENU_TEXT);
    }

    #[test]
    fn the_newest_ready_kernel_is_booted_when_a_newer_one_is_not_ready() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &NVIDIA_MODULES)
            .kernel("6.18.11_1", &["nvidia"]);
        assert_eq!(
            root.settle(),
            Settled::Moved {
                from: "6.18.9_1".into(),
                to: "6.18.10_1".into(),
                held: Some((
                    "6.18.11_1".into(),
                    vec!["NVIDIA's nvidia-modeset, nvidia-drm, nvidia-uvm modules".into()]
                )),
            }
        );
        assert!(matches!(root.settle(), Settled::Held { .. }));
    }

    #[test]
    fn an_older_kernel_is_never_booted_in_place_of_one_the_menu_names() {
        let root = Root::with_menu().kernel("6.18.9_1", &[]).kernel("6.18.8_1", &[]);
        assert_eq!(root.settle(), Settled::Boots("6.18.9_1".into()));
        let odd = MENU_TEXT.replace("6.18.9_1", "6.18.9-custom");
        fs::write(root.path(MENU), odd).unwrap();
        let root = root.kernel("6.18.9-custom", &[]);
        assert_eq!(root.settle(), Settled::Boots("6.18.9-custom".into()));
    }

    #[test]
    fn as_the_kernel_hook_a_kernel_not_ready_yet_is_only_noted() {
        let held = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &[]);
        let unready = Root::with_menu().nvidia().kernel("6.18.9_1", &[]);
        for root in [held, unready] {
            let mut said = String::new();
            as_hook(root.0.path(), &mut |text| said.push_str(text)).unwrap();
            assert_eq!(said, format!("{HOOK_NOTE}\n"));
        }
        let ready = Root::with_menu().kernel("6.18.9_1", &[]).kernel("6.18.10_1", &[]);
        let mut said = String::new();
        as_hook(ready.0.path(), &mut |text| said.push_str(text)).unwrap();
        assert_eq!(said, "The next boot uses kernel 6.18.10_1, in place of 6.18.9_1.\n");
    }

    #[test]
    fn as_the_kernel_hook_a_menu_it_cannot_read_is_still_an_error() {
        let root = Root::with_menu();
        fs::write(root.path(MENU), "menuentry {}\n").unwrap();
        assert!(as_hook(root.0.path(), &mut |_| {}).is_err());
        assert!(main(&["--quiet".into()]).is_err());
    }

    #[test]
    fn an_update_that_moves_to_a_ready_kernel_still_fails_on_a_newer_one_held_back() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &NVIDIA_MODULES)
            .kernel("6.18.11_1", &[]);
        let message = after_packages(root.0.path(), true, &mut |_| {}).unwrap_err();
        assert!(
            message.starts_with("The next boot uses kernel 6.18.10_1, in place of 6.18.9_1. Kernel 6.18.11_1 lacks"),
            "{message}"
        );
        assert_eq!(root.menu(), MENU_TEXT.replace("6.18.9_1", "6.18.10_1"));
    }

    #[test]
    fn kernel_versions_compare_by_their_numbers_then_their_revision() {
        assert!(kernel_version("6.18.10_1") > kernel_version("6.18.9_1"));
        assert!(kernel_version("6.18.9_2") > kernel_version("6.18.9_1"));
        assert!(kernel_version("6.9.1_1") < kernel_version("6.18.1_1"));
        assert!(kernel_version("6.18.1_1") > kernel_version("6.18_1"));
        assert!(kernel_version("6.18.10_1") > kernel_version("6.18_1"));
        assert_eq!(kernel_version("6.18_1"), kernel_version("6.18_1"));
        assert_eq!(kernel_version("6.18.10_1.old"), None);
    }

    #[test]
    fn a_kernel_image_of_another_name_is_not_a_kernel_to_boot() {
        let root = Root::with_menu().kernel("6.18.9_1", &[]);
        fs::write(root.path("boot/vmlinuz-6.18.9_1.old"), "kernel").unwrap();
        assert_eq!(root.settle(), Settled::Boots("6.18.9_1".into()));
    }
    fn running(root: Root, version: &str) -> Root {
        fs::create_dir_all(root.path("proc/sys/kernel")).unwrap();
        fs::write(root.path("proc/sys/kernel/osrelease"), format!("{version}\n")).unwrap();
        root
    }

    fn old(root: &Root) -> Vec<String> {
        kernels(root.0.path()).unwrap().old
    }

    #[test]
    fn only_kernels_before_the_one_that_ran_last_are_old() {
        let root = Root::with_menu()
            .kernel("6.12.30_1", &[])
            .kernel("6.18.7_1", &[])
            .kernel("6.18.8_1", &[])
            .kernel("6.18.9_1", &[]);
        let root = running(root, "6.18.9_1");
        assert_eq!(old(&root), ["6.12.30_1", "6.18.7_1"]);

        let root = root.kernel("6.18.10_1", &[]);
        assert!(matches!(root.settle(), Settled::Moved { .. }));
        assert_eq!(old(&root), ["6.12.30_1", "6.18.7_1"]);

        let root = running(root, "6.18.10_1");
        assert_eq!(old(&root), ["6.12.30_1", "6.18.7_1", "6.18.8_1"]);
    }

    #[test]
    fn a_kernel_held_back_does_not_take_the_place_of_the_last_one_that_can_boot() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.7_1", &NVIDIA_MODULES)
            .kernel("6.18.8_1", &NVIDIA_MODULES)
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &[]);
        assert!(matches!(root.settle(), Settled::Held { .. }));
        let root = root.kernel("6.18.11_1", &NVIDIA_MODULES);
        assert!(matches!(root.settle(), Settled::Moved { .. }));
        let root = running(root, "6.18.11_1");
        assert_eq!(old(&root), ["6.18.7_1", "6.18.8_1", "6.18.10_1"]);

        for version in ["6.18.7_1", "6.18.8_1", "6.18.9_1"] {
            fs::remove_file(root.path(&format!("boot/initramfs-{version}.img"))).unwrap();
        }
        assert_eq!(old(&root), ["6.18.7_1", "6.18.8_1", "6.18.9_1"]);
    }

    #[test]
    fn no_kernel_is_old_while_what_the_machine_starts_with_is_not_known() {
        let full = || {
            let root = Root::with_menu()
                .kernel("6.18.7_1", &[])
                .kernel("6.18.8_1", &[])
                .kernel("6.18.9_1", &[]);
            running(root, "6.18.9_1")
        };
        assert_eq!(old(&full()), ["6.18.7_1"]);

        let no_menu = full();
        fs::remove_file(no_menu.path(MENU)).unwrap();
        assert!(old(&no_menu).is_empty());

        let not_ready = full();
        fs::remove_file(not_ready.path("boot/initramfs-6.18.9_1.img")).unwrap();
        assert!(old(&not_ready).is_empty());

        assert!(old(&running(full(), "6.18.9-custom")).is_empty());

        let unreadable = full();
        fs::write(unreadable.path(MENU), "menuentry {}\n").unwrap();
        assert!(kernels(unreadable.0.path()).is_err());
        let unknown = full();
        fs::remove_file(unknown.path("proc/sys/kernel/osrelease")).unwrap();
        assert!(kernels(unknown.0.path()).is_err());
    }

    proptest! {
        #[test]
        fn the_running_kernel_the_menus_the_newest_before_that_can_boot_and_every_newer_one_are_never_old(
            there in prop::collection::btree_set((6..8_u8, 0..4_u8, prop::option::of(0..12_u8), 1..3_u8), 1..9),
            odd in prop::collection::vec("[0-9a-z.-]{1,9}", 0..3),
            running in any::<prop::sample::Index>(),
            menus in any::<prop::sample::Index>(),
            can_boot in prop::collection::vec(any::<bool>(), 9),
        ) {
            let name = |(major, minor, patch, revision): &(u8, u8, Option<u8>, u8)| match patch {
                Some(patch) => format!("{major}.{minor}.{patch}_{revision}"),
                None => format!("{major}.{minor}_{revision}"),
            };
            let in_order: Vec<String> = there.iter().map(name).collect();
            let running = running.index(in_order.len());
            let menus = in_order[menus.index(in_order.len())].clone();
            let mut all: Vec<String> = in_order.iter().rev().chain(&odd).cloned().collect();
            all.rotate_left(1);

            let boots = |version: &str| Ok(can_boot[in_order.iter().position(|there| there == version).unwrap()]);
            let old = old_among(&all, &in_order[running], &menus, &boots).unwrap();
            let old: BTreeSet<String> = old.into_iter().collect();
            let falls_back_to = (0..running).rev().find(|index| can_boot[*index]).or(running.checked_sub(1));
            let expected: BTreeSet<String> = (0..running)
                .filter(|index| Some(*index) != falls_back_to && in_order[*index] != menus)
                .map(|index| in_order[index].clone())
                .collect();
            prop_assert_eq!(old, expected);
        }
    }
}
