//! Whether the machine has to restart before all of an update is in use.
//!
//! Only what goes wrong or stays unused until then is a reason. The old
//! runit, D-Bus, seatd and Mesa go on working beside their new files, and
//! naming them would ask for a restart after most updates.

use crate::boot_kernel;
use crowbar_ipc::root_helper::RestartReason;
use std::fs;
use std::path::Path;

pub(crate) fn reasons(root: &Path) -> Vec<RestartReason> {
    let boots = boot_kernel::boots(root).unwrap_or(None);
    if boots.as_ref().is_some_and(|(_, lacks)| !lacks.is_empty()) {
        return Vec::new();
    }
    let read = |path: &str| fs::read_to_string(root.join(path)).ok();
    let kernel = read("proc/sys/kernel/osrelease")
        .zip(boots)
        .is_some_and(|(running, (boots, _))| running.trim() != boots);
    let graphics_driver = read("sys/module/nvidia/version")
        .is_some_and(|loaded| !root.join(format!("usr/src/nvidia-{}", loaded.trim())).exists());
    let core_library =
        read("proc/self/maps").is_some_and(|maps| maps.lines().any(|line| line.ends_with("/libc.so.6 (deleted)")));
    [
        (kernel, RestartReason::Kernel),
        (graphics_driver, RestartReason::GraphicsDriver),
        (core_library, RestartReason::CoreLibrary),
    ]
    .into_iter()
    .filter_map(|(needed, reason)| needed.then_some(reason))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: &str = "7f00-7f01 r-xp 00000000 00:1c 91 /usr/lib/libc.so.6";

    fn root(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let settled = [
            ("proc/sys/kernel/osrelease", "6.18.69_1\n"),
            ("proc/self/maps", HELD),
            (
                "boot/grub/crowbar-system.cfg",
                "linux $crowbar_path/boot/vmlinuz-6.18.69_1 rw\ninitrd $crowbar_path/boot/initramfs-6.18.69_1.img\n",
            ),
            ("boot/vmlinuz-6.18.69_1", ""),
            ("boot/initramfs-6.18.69_1.img", ""),
        ];
        for (path, text) in settled.iter().chain(files) {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        root
    }

    #[test]
    fn each_reason_is_found_by_itself_and_a_current_system_has_none() {
        let new_menu = (
            "boot/grub/crowbar-system.cfg",
            "linux $crowbar_path/boot/vmlinuz-6.18.70_1 rw\ninitrd $crowbar_path/boot/initramfs-6.18.70_1.img\n",
        );
        let nvidia_modules = [
            (
                "usr/lib/modules/6.18.69_1/modules.dep",
                "a/nvidia.ko:\na/nvidia-modeset.ko:\na/nvidia-drm.ko:\na/nvidia-uvm.ko:\n",
            ),
            ("usr/lib/modules/6.18.69_1/a/nvidia.ko", ""),
            ("usr/lib/modules/6.18.69_1/a/nvidia-modeset.ko", ""),
            ("usr/lib/modules/6.18.69_1/a/nvidia-drm.ko", ""),
            ("usr/lib/modules/6.18.69_1/a/nvidia-uvm.ko", ""),
            ("sys/module/nvidia/version", "620.85.02\n"),
        ];
        let with_nvidia = |source| [&nvidia_modules[..], &[(source, "")]].concat();
        let replaced = format!("{HELD} (deleted)");
        for (files, expected) in [
            (vec![], vec![]),
            (
                vec![
                    new_menu,
                    ("boot/vmlinuz-6.18.70_1", ""),
                    ("boot/initramfs-6.18.70_1.img", ""),
                ],
                vec![RestartReason::Kernel],
            ),
            (with_nvidia("usr/src/nvidia-620.85.02/dkms.conf"), vec![]),
            (
                with_nvidia("usr/src/nvidia-625.10/dkms.conf"),
                vec![RestartReason::GraphicsDriver],
            ),
            (
                vec![("proc/self/maps", replaced.as_str())],
                vec![RestartReason::CoreLibrary],
            ),
            (vec![new_menu, ("proc/self/maps", replaced.as_str())], vec![]),
        ] {
            assert_eq!(reasons(root(&files).path()), expected, "{files:?}");
        }
    }
}
