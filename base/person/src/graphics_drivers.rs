//! What keeps a program from loading NVIDIA's user-space driver on a machine
//! with no NVIDIA display device.
//!
//! Base carries NVIDIA's driver in every image, and its Vulkan and EGL
//! manifests sit beside Mesa's. Without NVIDIA's GPU, a program that sets up
//! Vulkan or EGL still loads NVIDIA's libraries, which run the setuid
//! `nvidia-modprobe` several times to look for a device, and that costs an
//! app a large part of its start. The Vulkan loader skips the manifests
//! `VK_LOADER_DRIVERS_DISABLE` names, and libglvnd reads the EGL vendor
//! manifests `__EGL_VENDOR_LIBRARY_FILENAMES` lists in place of its
//! directory. Both ignore them in a setuid program.

use std::path::Path;

/// Where the kernel lists the machine's PCI devices.
const PCI_DEVICES: &str = "/sys/bus/pci/devices";
/// Where libglvnd finds the EGL vendors' manifests.
const EGL_VENDORS: &str = "/usr/share/glvnd/egl_vendor.d";
/// The Vulkan loader's list of driver manifests it skips, by file name.
const VULKAN_DRIVERS_DISABLE: &str = "VK_LOADER_DRIVERS_DISABLE";
/// libglvnd's list of the EGL vendor manifests it loads, by full path.
const EGL_VENDOR_FILENAMES: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
/// NVIDIA's Vulkan driver manifest.
const NVIDIA_VULKAN_DRIVER: &str = "nvidia_icd.json";
/// NVIDIA's EGL vendor manifest.
const NVIDIA_EGL_VENDOR: &str = "10_nvidia.json";
/// NVIDIA's PCI vendor ID.
const NVIDIA: u32 = 0x10de;
/// The PCI base class of a display controller: VGA, XGA, 3D, and others.
const DISPLAY_CONTROLLER: u32 = 0x03;

/// What a program is given so it loads no NVIDIA driver on this machine:
/// nothing where an NVIDIA display device is, or where the machine's PCI
/// devices cannot be read; otherwise `VK_LOADER_DRIVERS_DISABLE` naming
/// NVIDIA's Vulkan manifest, and `__EGL_VENDOR_LIBRARY_FILENAMES` listing
/// every other EGL vendor's manifest.
pub fn driver_environment() -> Vec<(String, String)> {
    driver_environment_at(Path::new(PCI_DEVICES), Path::new(EGL_VENDORS))
}

fn driver_environment_at(pci_devices: &Path, egl_vendors: &Path) -> Vec<(String, String)> {
    if has_nvidia_display(pci_devices) != Some(false) {
        return vec![];
    }
    let vulkan = (VULKAN_DRIVERS_DISABLE.to_string(), NVIDIA_VULKAN_DRIVER.to_string());
    let egl = egl_vendors_but_nvidia(egl_vendors).map(|list| (EGL_VENDOR_FILENAMES.to_string(), list));
    std::iter::once(vulkan).chain(egl).collect()
}

/// Whether a PCI device in `pci_devices` is NVIDIA's display controller, as
/// `nvidia-modprobe` looks for one, or nothing if the folder cannot be read.
fn has_nvidia_display(pci_devices: &Path) -> Option<bool> {
    let devices = std::fs::read_dir(pci_devices).ok()?;
    Some(devices.flatten().any(|device| {
        let device = device.path();
        hex_value(&device.join("vendor")) == Some(NVIDIA)
            && hex_value(&device.join("class")).is_some_and(|class| class >> 16 == DISPLAY_CONTROLLER)
    }))
}

fn hex_value(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    u32::from_str_radix(text.trim().strip_prefix("0x")?, 16).ok()
}

/// The full paths of the EGL vendor manifests in `dir` but NVIDIA's, in the
/// order libglvnd loads them, joined as libglvnd reads its list, or nothing
/// if none is left or `dir` cannot be read.
fn egl_vendors_but_nvidia(dir: &Path) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".json") && name != NVIDIA_EGL_VENDOR && !name.contains(':'))
        .collect();
    names.sort();
    (!names.is_empty()).then(|| {
        names
            .iter()
            .map(|name| dir.join(name).display().to_string())
            .collect::<Vec<_>>()
            .join(":")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::TempDir;

    struct Machine {
        dir: TempDir,
    }

    impl Machine {
        fn new() -> Self {
            let machine = Self {
                dir: TempDir::new().unwrap(),
            };
            std::fs::create_dir_all(machine.pci()).unwrap();
            std::fs::create_dir_all(machine.egl()).unwrap();
            machine
        }

        fn pci(&self) -> PathBuf {
            self.dir.path().join("sys/bus/pci/devices")
        }

        fn egl(&self) -> PathBuf {
            self.dir.path().join("usr/share/glvnd/egl_vendor.d")
        }

        fn device(self, address: &str, vendor: &str, class: &str) -> Self {
            let device = self.pci().join(address);
            std::fs::create_dir_all(&device).unwrap();
            std::fs::write(device.join("vendor"), format!("{vendor}\n")).unwrap();
            std::fs::write(device.join("class"), format!("{class}\n")).unwrap();
            self
        }

        fn egl_vendor(self, name: &str) -> Self {
            std::fs::write(self.egl().join(name), "{}").unwrap();
            self
        }

        fn environment(&self) -> Vec<(String, String)> {
            driver_environment_at(&self.pci(), &self.egl())
        }

        fn vendor_path(&self, name: &str) -> String {
            self.egl().join(name).display().to_string()
        }
    }

    fn with_mesa_and_nvidia() -> Machine {
        Machine::new()
            .device("0000:00:00.0", "0x8086", "0x060000")
            .egl_vendor("10_nvidia.json")
            .egl_vendor("50_mesa.json")
    }

    #[test]
    fn without_an_nvidia_display_device_a_program_skips_nvidias_vulkan_and_egl_drivers() {
        let machine = with_mesa_and_nvidia().device("0000:00:02.0", "0x8086", "0x030000");
        assert_eq!(
            machine.environment(),
            [
                ("VK_LOADER_DRIVERS_DISABLE".to_string(), "nvidia_icd.json".to_string()),
                (
                    "__EGL_VENDOR_LIBRARY_FILENAMES".to_string(),
                    machine.vendor_path("50_mesa.json")
                ),
            ]
        );
    }

    #[test]
    fn an_nvidia_display_device_leaves_the_environment_as_it_is() {
        for class in ["0x030000", "0x030200", "0x038000"] {
            let machine = with_mesa_and_nvidia().device("0000:01:00.0", "0x10de", class);
            assert_eq!(machine.environment(), [], "class {class}");
        }
    }

    #[test]
    fn an_nvidia_device_that_is_no_display_controller_does_not_count() {
        let machine = with_mesa_and_nvidia().device("0000:01:00.1", "0x10de", "0x040300");
        assert_eq!(machine.environment()[0].0, "VK_LOADER_DRIVERS_DISABLE");
    }

    #[test]
    fn unreadable_pci_devices_leave_the_environment_as_it_is() {
        let machine = with_mesa_and_nvidia();
        std::fs::remove_dir_all(machine.pci()).unwrap();
        assert_eq!(machine.environment(), []);
    }

    #[test]
    fn every_other_egl_vendor_is_listed_in_libglvnds_order() {
        let machine = with_mesa_and_nvidia()
            .egl_vendor("60_other.json")
            .egl_vendor("05_first.json")
            .egl_vendor("README")
            .egl_vendor("a:b.json");
        std::fs::create_dir(machine.egl().join("70_dir.json")).unwrap();
        let environment: std::collections::HashMap<_, _> = machine.environment().into_iter().collect();
        assert_eq!(
            environment["__EGL_VENDOR_LIBRARY_FILENAMES"],
            ["05_first.json", "50_mesa.json", "60_other.json"]
                .map(|name| machine.vendor_path(name))
                .join(":")
        );
    }

    #[test]
    fn no_egl_list_is_given_when_none_would_remain_or_the_folder_cannot_be_read() {
        let nvidia_alone = Machine::new().egl_vendor("10_nvidia.json");
        assert_eq!(
            nvidia_alone.environment(),
            [("VK_LOADER_DRIVERS_DISABLE".to_string(), "nvidia_icd.json".to_string())]
        );
        let no_folder = Machine::new();
        std::fs::remove_dir_all(no_folder.egl()).unwrap();
        assert_eq!(
            no_folder.environment(),
            [("VK_LOADER_DRIVERS_DISABLE".to_string(), "nvidia_icd.json".to_string())]
        );
    }
}
