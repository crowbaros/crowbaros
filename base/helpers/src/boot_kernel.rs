//! Which kernel the system root boots. Base's boot menu names one kernel, and
//! a package update leaves the kernels it replaces in `/boot`. The menu moves
//! to the newest kernel there only once that kernel can boot the desktop: its
//! initramfs is built and, where DKMS builds NVIDIA's module, so is the
//! module. xbps reports success when DKMS fails, so this is what tells the
//! person. Void runs it as a kernel hook after DKMS and dracut, and the root
//! helper runs it after every software act.

use crate::snapshots::boot_version;
use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::Path;

/// The boot menu, relative to the system root.
const MENU: &str = "boot/grub/crowbar-system.cfg";
/// Where DKMS keeps NVIDIA's module source and build logs, relative to the
/// system root. It exists only where NVIDIA's driver is installed.
const NVIDIA_DKMS: &str = "var/lib/dkms/nvidia";
/// NVIDIA's kernel modules. Fulcrum needs the first three.
const NVIDIA_MODULES: [&str; 4] = ["nvidia", "nvidia-modeset", "nvidia-drm", "nvidia-uvm"];

/// What the boot menu holds after [`settle`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Settled {
    /// The root has no Base boot menu: an image still being built.
    NoMenu,
    /// The menu's kernel is the newest, and it is ready.
    Boots(String),
    /// The menu moved from one kernel to a newer one that is ready.
    Moved { from: String, to: String },
    /// A newer kernel is not ready, so the menu keeps the kernel it had.
    Held {
        boots: String,
        newer: String,
        lacks: Vec<String>,
    },
    /// The menu's own kernel is not ready, and no newer one is.
    Unready { boots: String, lacks: Vec<String> },
}

impl Settled {
    /// What the person is told: a line for a kernel the next boot uses, and
    /// an error for one it cannot.
    pub(crate) fn outcome(&self) -> Result<Option<String>, String> {
        match self {
            Self::NoMenu | Self::Boots(_) => Ok(None),
            Self::Moved { from, to } => Ok(Some(format!("The next boot uses kernel {to}, in place of {from}."))),
            Self::Held { boots, newer, lacks } => Err(format!(
                "Kernel {newer} lacks {}, so the machine keeps booting kernel {boots}.{}",
                lacks.join(", "),
                build_log_hint(lacks)
            )),
            Self::Unready { boots, lacks } => Err(format!(
                "Kernel {boots}, the one the machine boots, lacks {}.{}",
                lacks.join(", "),
                build_log_hint(lacks)
            )),
        }
    }
}

fn build_log_hint(lacks: &[String]) -> String {
    if lacks.iter().any(|lack| lack.contains("NVIDIA")) {
        format!(" NVIDIA's DKMS build did not finish; its make.log is under /{NVIDIA_DKMS}.")
    } else {
        String::new()
    }
}

/// Moves the boot menu in `root` to the newest kernel in its `/boot` when
/// that kernel is ready, and says what the menu boots.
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
    let newest = newest_kernel(root)?;
    if let Some(newer) = newest.filter(|newest| compare_versions(newest, &boots) == Ordering::Greater) {
        let lacks = lacks(root, &newer)?;
        if !lacks.is_empty() {
            return Ok(Settled::Held { boots, newer, lacks });
        }
        let moved = menu
            .replace(&format!("vmlinuz-{boots} "), &format!("vmlinuz-{newer} "))
            .replace(&format!("initramfs-{boots}.img"), &format!("initramfs-{newer}.img"))
            .replace(&format!("kernel {boots})"), &format!("kernel {newer})"));
        let staged = menu_path.with_extension("cfg.new");
        fs::write(&staged, moved)?;
        fs::File::open(&staged)?.sync_all()?;
        fs::rename(&staged, &menu_path)?;
        return Ok(Settled::Moved { from: boots, to: newer });
    }
    let lacks = lacks(root, &boots)?;
    if lacks.is_empty() {
        Ok(Settled::Boots(boots))
    } else {
        Ok(Settled::Unready { boots, lacks })
    }
}

/// What kernel `version` in `root` lacks to boot the desktop.
fn lacks(root: &Path, version: &str) -> io::Result<Vec<String>> {
    let mut lacks = Vec::new();
    if !root.join(format!("boot/vmlinuz-{version}")).is_file() {
        lacks.push("its kernel image".to_string());
    }
    if !root.join(format!("boot/initramfs-{version}.img")).is_file() {
        lacks.push("its initramfs".to_string());
    }
    if root.join(NVIDIA_DKMS).is_dir() {
        let listed = match fs::read_to_string(root.join(format!("usr/lib/modules/{version}/modules.dep"))) {
            Ok(listed) => listed,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let names: Vec<&str> = listed
            .lines()
            .filter_map(|line| line.split(':').next()?.rsplit('/').next()?.split(".ko").next())
            .collect();
        let missing: Vec<&str> = NVIDIA_MODULES
            .into_iter()
            .filter(|module| !names.contains(module))
            .collect();
        if !missing.is_empty() {
            lacks.push(format!("NVIDIA's {} module", missing.join(", ")));
        }
    }
    Ok(lacks)
}

/// The newest kernel version in `root`'s `/boot`, by its image.
fn newest_kernel(root: &Path) -> io::Result<Option<String>> {
    let mut newest: Option<String> = None;
    for entry in fs::read_dir(root.join("boot"))? {
        let name = entry?.file_name();
        let Some(version) = name.to_str().and_then(|name| name.strip_prefix("vmlinuz-")) else {
            continue;
        };
        if newest
            .as_deref()
            .is_none_or(|newest| compare_versions(version, newest) == Ordering::Greater)
        {
            newest = Some(version.to_string());
        }
    }
    Ok(newest)
}

/// Compares two kernel versions by their runs of digits as numbers and the
/// rest as text, so `6.18.9_1` comes before `6.18.10_1`.
fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parts(version: &str) -> Vec<(u8, u64, &str)> {
        let mut parts = Vec::new();
        let mut rest = version;
        while let Some(first) = rest.chars().next() {
            let digit = first.is_ascii_digit();
            let end = rest.find(|c: char| c.is_ascii_digit() != digit).unwrap_or(rest.len());
            let (part, tail) = rest.split_at(end);
            parts.push(if digit {
                (0, part.parse().unwrap_or(u64::MAX), "")
            } else {
                (1, 0, part)
            });
            rest = tail;
        }
        parts
    }
    parts(a).cmp(&parts(b))
}

/// Settles the boot menu in `root` after a software act changed packages,
/// writing a kernel the next boot moves to through `on_output`. Fails when
/// the next boot lacks something it needs.
pub(crate) fn after_packages(root: &Path, on_output: &mut dyn FnMut(&str)) -> Result<(), String> {
    let settled = settle(root).map_err(|e| format!("Packages changed, but the boot menu could not be settled: {e}"))?;
    match settled.outcome() {
        Ok(Some(line)) => {
            on_output(&format!("{line}\n"));
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(message) => Err(format!("Packages changed. {message}")),
    }
}

/// Settles the boot menu of the root named by the one argument, `/` by
/// default, and prints what it boots. Fails when the next boot lacks
/// something it needs.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
    let root = match args {
        [] => Path::new("/"),
        [root] => Path::new(root),
        _ => return Err("usage: crowbar-boot-kernel [ROOT]".into()),
    };
    let settled = settle(root).map_err(|e| format!("The boot menu could not be settled: {e}"))?;
    if let Some(line) = settled.outcome()? {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
                to: "6.18.10_1".into()
            }
        );
        assert_eq!(root.menu(), MENU_TEXT.replace("6.18.9_1", "6.18.10_1"));
        assert_eq!(root.settle(), Settled::Boots("6.18.10_1".into()));
    }

    #[test]
    fn a_newer_kernel_whose_nvidia_build_failed_is_not_booted_and_the_update_says_so() {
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
                lacks: vec!["NVIDIA's nvidia-modeset, nvidia-drm module".into()],
            }
        );
        assert_eq!(root.menu(), MENU_TEXT);
        let message = settled.outcome().unwrap_err();
        assert!(message.contains("keeps booting kernel 6.18.9_1"), "{message}");
        assert!(message.contains("/var/lib/dkms/nvidia"), "{message}");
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
    fn a_booted_kernel_that_lost_nvidias_module_is_reported() {
        let root = Root::with_menu().nvidia().kernel("6.18.9_1", &["nvidia"]);
        let settled = root.settle();
        let message = settled.outcome().unwrap_err();
        assert!(
            message.starts_with("Kernel 6.18.9_1, the one the machine boots, lacks NVIDIA's"),
            "{message}"
        );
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
    fn a_software_act_says_which_kernel_the_next_boot_uses_or_why_it_cannot() {
        let root = Root::with_menu()
            .nvidia()
            .kernel("6.18.9_1", &NVIDIA_MODULES)
            .kernel("6.18.10_1", &NVIDIA_MODULES);
        let mut said = String::new();
        after_packages(root.0.path(), &mut |text| said.push_str(text)).unwrap();
        assert_eq!(said, "The next boot uses kernel 6.18.10_1, in place of 6.18.9_1.\n");

        let root = root.kernel("6.18.11_1", &[]);
        let message = after_packages(root.0.path(), &mut |_| {}).unwrap_err();
        assert!(
            message.starts_with("Packages changed. Kernel 6.18.11_1 lacks NVIDIA's"),
            "{message}"
        );
    }

    #[test]
    fn kernel_versions_compare_by_their_numbers() {
        assert_eq!(compare_versions("6.18.10_1", "6.18.9_1"), Ordering::Greater);
        assert_eq!(compare_versions("6.18.9_2", "6.18.9_1"), Ordering::Greater);
        assert_eq!(compare_versions("6.9.1_1", "6.18.1_1"), Ordering::Less);
        assert_eq!(compare_versions("6.18_1", "6.18_1"), Ordering::Equal);
    }
}
