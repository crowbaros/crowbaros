use super::super::SystemTools;
use super::super::clean_up::{CleanUp, Leftovers, Tools};
use super::wait_until;
use crowbar_ipc::package_use::split_package;
use crowbar_ipc::root_helper::OutputStream;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tempfile::TempDir;

#[derive(Clone, Default)]
struct Package {
    version: String,
    is_chosen: bool,
    files: Vec<String>,
    alternatives: Vec<String>,
    needs: Vec<String>,
}

pub(in crate::root_helper) struct StandIn {
    root: TempDir,
    packages: Mutex<BTreeMap<String, Package>>,
    refuses_to_remove: bool,
    hides_the_owners: bool,
    ran: Mutex<Vec<String>>,
}

const BYTES: u64 = 1000;

impl StandIn {
    pub(super) fn new() -> Self {
        let system = Self {
            root: tempfile::tempdir().unwrap(),
            packages: Mutex::default(),
            refuses_to_remove: false,
            hides_the_owners: false,
            ran: Mutex::default(),
        };
        for folder in [
            "var/service",
            "usr/local/bin",
            "etc/sv",
            "var/cache/xbps",
            "var/db/xbps",
            "boot",
        ] {
            fs::create_dir_all(system.at(folder)).unwrap();
        }
        fs::set_permissions(system.at("var/cache/xbps"), fs::Permissions::from_mode(0o755)).unwrap();
        system.kernel("6.18.70_1");
        system.runs("6.18.70_1");
        system.boots("6.18.70_1");
        system
    }

    pub(super) fn clean_up(&self) -> CleanUp<'_> {
        CleanUp {
            root: self.root.path(),
            tools: self,
        }
    }

    pub(super) fn at(&self, path: &str) -> PathBuf {
        self.root.path().join(path.trim_start_matches('/'))
    }

    pub(super) fn write(&self, path: &str, text: &str) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub(super) fn kernel(&self, version: &str) {
        for file in [
            "boot/vmlinuz-VERSION",
            "boot/initramfs-VERSION.img",
            "usr/lib/modules/VERSION/a/b.ko",
        ] {
            self.write(&file.replace("VERSION", version), "0123456789");
        }
    }

    pub(super) fn runs(&self, version: &str) {
        self.write("proc/sys/kernel/osrelease", &format!("{version}\n"));
    }

    pub(super) fn boots(&self, version: &str) {
        self.write(
            "boot/grub/crowbar-system.cfg",
            &format!(
                "linux $crowbar_path/boot/vmlinuz-{version} rw\ninitrd $crowbar_path/boot/initramfs-{version}.img\n"
            ),
        );
    }

    fn package(&self, name: &str, version: &str, files: &[&str], needs: &[&str], is_chosen: bool) {
        let package = Package {
            version: version.into(),
            is_chosen,
            files: files.iter().map(ToString::to_string).collect(),
            alternatives: Vec::new(),
            needs: needs.iter().map(ToString::to_string).collect(),
        };
        self.packages.lock().unwrap().insert(name.into(), package);
    }

    pub(super) fn unneeded(&self, name: &str, files: &[&str]) {
        self.package(name, "1.0_1", files, &[], false);
    }

    fn not_needed(&self) -> BTreeSet<String> {
        let packages = self.packages.lock().unwrap();
        let mut needed: Vec<&String> = packages
            .iter()
            .filter(|(_, package)| package.is_chosen)
            .map(|(name, _)| name)
            .collect();
        let mut stay = BTreeSet::new();
        while let Some(name) = needed.pop() {
            if stay.insert(name.clone()) {
                needed.extend(packages.get(name).map_or(&[][..], |package| &package.needs));
            }
        }
        packages.keys().filter(|name| !stay.contains(*name)).cloned().collect()
    }

    fn identifiers(&self, are: impl Fn(&str, &Package) -> bool) -> String {
        let packages = self.packages.lock().unwrap();
        packages
            .iter()
            .filter(|(name, package)| are(name, package))
            .map(|(name, package)| format!("{name}-{}\n", package.version))
            .collect()
    }

    pub(super) fn installed(&self) -> BTreeSet<String> {
        self.packages.lock().unwrap().keys().cloned().collect()
    }

    pub(super) fn ran(&self) -> Vec<String> {
        self.ran.lock().unwrap().clone()
    }

    fn leftovers(&self, keep: &[&str]) -> Leftovers {
        self.clean_up().leftovers(&named(keep), None)
    }

    fn clears(&self, goes: &Leftovers) -> crowbar_ipc::root_helper::CleanedUp {
        self.clean_up().clear(goes, &mut |_, _| {})
    }
}

impl Tools for StandIn {
    fn query(&self, args: &[&str]) -> Result<Option<String>, String> {
        let not_needed = self.not_needed();
        let package = |name: &str| self.packages.lock().unwrap().get(name).cloned().unwrap();
        Ok(Some(match args {
            ["-O"] => self.identifiers(|name, _| not_needed.contains(name)),
            ["-l"] => self
                .identifiers(|_, _| true)
                .lines()
                .map(|identifier| format!("ii {identifier}   Something\n"))
                .collect(),
            ["-f", name] if package(name).files.is_empty() => return Ok(None),
            ["-f", name] => package(name).files.join("\n"),
            ["-p", "alternatives", name] => package(name).alternatives.join("\n"),
            ["-X", name] => self.identifiers(|_, package| package.needs.iter().any(|need| need == name)),
            ["-o", "/boot/vmlinuz-*"] if self.hides_the_owners => {
                return Err("xbps-query (exit status: 1): ERROR".into());
            }
            ["-o", "/boot/vmlinuz-*"] => self
                .packages
                .lock()
                .unwrap()
                .iter()
                .flat_map(|(name, package)| {
                    let images = package.files.iter().filter(|file| file.starts_with("/boot/vmlinuz-"));
                    images.map(move |file| format!("{name}-{}: {file} (regular file)\n", package.version))
                })
                .collect(),
            _ => panic!("no such query: {args:?}"),
        }))
    }

    fn would_remove(&self, packages: &[&str]) -> Result<String, String> {
        let all = self.packages.lock().unwrap();
        for (name, package) in all.iter().filter(|(name, _)| !packages.contains(&name.as_str())) {
            if let Some(broken) = package.needs.iter().find(|need| packages.contains(&need.as_str())) {
                return Err(format!("{broken} in transaction breaks installed pkg `{name}'"));
            }
        }
        Ok(packages
            .iter()
            .map(|name| {
                format!(
                    "{name}-{} remove noarch https://example.org {BYTES} 7\n",
                    all[*name].version
                )
            })
            .collect())
    }

    fn would_install(&self, _packages: &[&str]) -> Result<String, String> {
        unreachable!()
    }

    fn run(
        &self,
        program: &str,
        args: Vec<String>,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<(), String> {
        self.ran.lock().unwrap().push(format!("{program} {}", args.join(" ")));
        on_output(OutputStream::Stdout, &format!("{program} runs\n"));
        match (program, args.as_slice()) {
            ("/usr/bin/xbps-remove", [yes, end, names @ ..]) => {
                assert_eq!((yes.as_str(), end.as_str()), ("-y", "--"));
                if self.refuses_to_remove {
                    return Err("xbps-remove (exit status: 19)".into());
                }
                let mut packages = self.packages.lock().unwrap();
                let files = names
                    .iter()
                    .filter_map(|name| packages.get(name))
                    .flat_map(|package| &package.files);
                for version in files.filter_map(|file| file.strip_prefix("/boot/vmlinuz-")) {
                    let initramfs = self.at(&format!("boot/initramfs-{version}.img"));
                    if initramfs.exists() {
                        fs::remove_file(initramfs).unwrap();
                    }
                }
                packages.retain(|name, _| !names.contains(name));
            }
            ("/usr/bin/vkpurge", [rm, versions @ ..]) => {
                assert_eq!(rm, "rm");
                let owned = self.query(&["-o", "/boot/vmlinuz-*"]).unwrap().unwrap();
                let running = fs::read_to_string(self.at("proc/sys/kernel/osrelease")).unwrap();
                for version in versions {
                    if version != running.trim() && !owned.contains(&format!("/boot/vmlinuz-{version} ")) {
                        fs::remove_file(self.at(&format!("boot/vmlinuz-{version}"))).unwrap();
                        let initramfs = self.at(&format!("boot/initramfs-{version}.img"));
                        if initramfs.exists() {
                            fs::remove_file(initramfs).unwrap();
                        }
                    }
                }
            }
            _ => panic!("no such command: {program} {args:?}"),
        }
        Ok(())
    }
}

pub(super) fn named(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(ToString::to_string).collect()
}

fn packages_in(leftovers: &Leftovers) -> BTreeSet<String> {
    leftovers.packages.iter().map(|package| package.name.clone()).collect()
}

#[test]
fn a_library_only_a_crowbaros_program_needs_stays_with_what_it_needs_and_an_unused_one_goes() {
    let system = StandIn::new();
    system.package("base", "1_1", &["/usr/bin/base"], &["libneeded"], true);
    system.unneeded("libneeded", &["/usr/lib/libneeded.so.1"]);
    system.package("libused", "2_1", &["/usr/lib/libused.so.1"], &["libdeep"], false);
    system.unneeded("libdeep", &["/usr/lib/libdeep.so.1"]);
    system.package(
        "libunused",
        "1.0_1",
        &["/usr/lib/libunused.so.1", "/usr/share/doc/libunused/README"],
        &["libbelow"],
        false,
    );
    system.unneeded("libbelow", &["/usr/lib/libbelow.so.1"]);
    system.unneeded("awk", &["/usr/bin/a-real-awk"]);
    system.packages.lock().unwrap().get_mut("awk").unwrap().alternatives = vec![
        "alternatives:".into(),
        "  awk:".into(),
        "  \tawk:/usr/bin/a-real-awk".into(),
    ];
    system.write("usr/local/bin/crowbar", "\u{7f}ELF libused.so.1 libc.so.6");
    system.write("etc/sv/crowbar/run", "#!/bin/sh\nawk '{ print }'\n");
    system.write("etc/ld.so.cache", "libunused.so.1 libbelow.so.1 libused.so.1");

    let goes = system.leftovers(&[]);
    assert_eq!(packages_in(&goes), named(&["libbelow", "libunused"]));
    assert!(goes.problems.is_empty());
    let cleaned = system.clears(&goes);
    assert_eq!(cleaned.packages, ["libbelow", "libunused"]);
    assert_eq!(cleaned.bytes, 2 * BYTES);
    assert!(cleaned.problems.is_empty());
    assert_eq!(system.ran(), ["/usr/bin/xbps-remove -y -- libbelow libunused"]);
    assert_eq!(
        system.installed(),
        named(&["awk", "base", "libdeep", "libneeded", "libused"])
    );

    fs::remove_file(system.at("usr/local/bin/crowbar")).unwrap();
    assert_eq!(packages_in(&system.leftovers(&[])), named(&["libdeep", "libused"]));
}

#[test]
fn a_package_goes_only_when_all_it_holds_is_found_by_name() {
    let system = StandIn::new();
    let stay: [(&str, &[&str]); 34] = [
        ("base-minimal", &[]),
        ("linux", &[]),
        ("linux-firmware-amd", &["/usr/lib/firmware/amdgpu/dcn_3_5_dmcub.bin"]),
        ("linux-firmware-intel", &["/usr/lib/firmware/i915/adlp_dmc.bin"]),
        (
            "sof-firmware",
            &["/usr/lib/firmware/intel/sof/sof-tgl.ri", "/usr/bin/sof-logger"],
        ),
        ("noto-fonts-ttf", &["/usr/share/fonts/noto/NotoSans-Regular.ttf"]),
        (
            "ca-certificates",
            &[
                "/usr/share/ca-certificates/mozilla/ISRG_Root_X1.crt",
                "/usr/bin/update-ca-certificates",
            ],
        ),
        ("tzdata", &["/usr/share/zoneinfo/Europe/Amsterdam", "/usr/bin/tzselect"]),
        (
            "shared-mime-info",
            &[
                "/usr/share/mime/packages/freedesktop.org.xml",
                "/usr/bin/update-mime-database",
            ],
        ),
        ("hicolor-icon-theme", &["/usr/share/icons/hicolor/index.theme"]),
        ("mesa", &["/usr/lib/libgallium-25.so", "/usr/lib/gbm/dri_gbm.so"]),
        (
            "mesa-vulkan-radeon",
            &[
                "/usr/lib/libvulkan_radeon.so",
                "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
            ],
        ),
        (
            "mesa-libEGL",
            &[
                "/usr/lib/libEGL_mesa.so.0",
                "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
            ],
        ),
        ("mesa-libGL", &["/usr/lib/libGLX_mesa.so.0"]),
        ("mesa-vaapi", &["/usr/lib/dri/radeonsi_drv_video.so"]),
        ("mesa-vdpau", &["/usr/lib/vdpau/libvdpau_radeonsi.so"]),
        (
            "nvidia-dkms",
            &["/usr/src/nvidia-620.85.02/dkms.conf", "/usr/lib/modprobe.d/nvidia.conf"],
        ),
        (
            "python3-gobject",
            &[
                "/usr/lib/python3.14/site-packages/gi/__init__.py",
                "/usr/lib/libpyg.so.0",
            ],
        ),
        ("perl-URI", &["/usr/share/perl5/vendor_perl/URI.pm"]),
        (
            "gtk4",
            &["/usr/lib/libgtk-4.so.1", "/usr/lib/girepository-1.0/Gtk-4.0.typelib"],
        ),
        (
            "gst-plugins-base1",
            &["/usr/bin/gst-play-1.0", "/usr/lib/gstreamer-1.0/libgstplayback.so"],
        ),
        (
            "libpipewire",
            &[
                "/usr/lib/libpipewire-0.3.so.0",
                "/usr/lib/pipewire-0.3/libpipewire-module-access.so",
            ],
        ),
        ("alsa-pipewire", &["/usr/lib/alsa-lib/libasound_module_pcm_pipewire.so"]),
        (
            "gdk-pixbuf",
            &[
                "/usr/lib/libgdk_pixbuf-2.0.so.0",
                "/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader-gif.so",
            ],
        ),
        (
            "gvfs",
            &[
                "/usr/libexec/gvfsd",
                "/usr/share/dbus-1/services/org.gtk.vfs.Daemon.service",
            ],
        ),
        (
            "xdg-desktop-portal-gtk",
            &[
                "/usr/libexec/xdg-desktop-portal-gtk",
                "/usr/share/xdg-desktop-portal/portals/gtk.portal",
            ],
        ),
        (
            "libwacom",
            &["/usr/lib/libwacom.so.9", "/usr/lib/udev/rules.d/65-libwacom.rules"],
        ),
        ("libsane", &["/usr/lib/libsane.so.1", "/usr/lib/sane/libsane-epson2.so"]),
        ("nss-mdns", &["/usr/lib/libnss_mdns_minimal.so.2"]),
        ("ntfs-3g", &["/usr/bin/ntfs-3g", "/usr/bin/mount.ntfs-3g"]),
        ("dosfstools", &["/usr/bin/fsck.fat", "/usr/bin/mkfs.fat"]),
        ("pam-u2f", &["/usr/bin/pamu2fcfg", "/usr/lib/security/pam_u2f.so"]),
        ("daemon", &["/usr/bin/daemond", "/etc/sv/daemond/run"]),
        (
            "gsettings-desktop-schemas",
            &["/usr/share/glib-2.0/schemas/org.gnome.desktop.interface.gschema.xml"],
        ),
    ];
    for (name, files) in stay {
        system.unneeded(name, files);
    }
    system.unneeded(
        "libplain",
        &["/usr/lib/libplain.so.1", "/usr/share/licenses/libplain/LICENSE"],
    );
    system.unneeded(
        "plain-tool",
        &["/usr/bin/plain-tool", "/usr/share/man/man1/plain-tool.1"],
    );
    let goes = system.leftovers(&[]);
    assert_eq!(packages_in(&goes), named(&["libplain", "plain-tool"]));
    assert!(goes.problems.is_empty());
}

#[test]
fn a_package_stays_for_a_use_by_another_name_through_a_link_or_in_opt() {
    let system = StandIn::new();
    for folder in ["opt/vendor", "srv"] {
        fs::create_dir_all(system.at(folder)).unwrap();
    }
    for name in ["postgresql", "openblas", "in-opt", "through-a-link", "unused"] {
        system.unneeded(name, &[&format!("/usr/lib/{name}-17/bin/{name}-real")]);
    }
    let alternative = |name: &str, link: &str| {
        system.packages.lock().unwrap().get_mut(name).unwrap().alternatives = vec![link.into()];
    };
    alternative(
        "postgresql",
        "  \t/usr/bin/psql:/usr/lib/postgresql-17/bin/postgresql-real",
    );
    alternative("openblas", "  \tlibblas.so.3:/usr/lib/libopenblas.so.0");
    system.write("usr/local/bin/backup", "#!/bin/sh\nexec psql\n");
    system.write("usr/local/bin/solve", "\u{7f}ELF libblas.so.3");
    system.write("opt/vendor/app", "in-opt-real");
    system.write("srv/program", "through-a-link-real");
    symlink("../../../srv/program", system.at("usr/local/bin/program")).unwrap();
    assert_eq!(packages_in(&system.leftovers(&[])), named(&["unused"]));
}

#[test]
fn a_name_to_keep_stays_and_one_that_is_not_there_does_nothing() {
    let system = StandIn::new();
    system.unneeded("nss", &["/usr/lib/libnss3.so"]);
    system.unneeded("gtk", &["/usr/lib/libgtk.so"]);
    assert_eq!(packages_in(&system.leftovers(&["nss", "nothing"])), named(&["gtk"]));
}

#[test]
fn downloads_stay_while_xbps_is_at_work() {
    let system = StandIn::new();
    system.write("var/cache/xbps/mesa-2_1.x86_64.xbps", "1234");
    system.write("var/db/xbps/lock", "");
    let at_work = fs::File::open(system.at("var/db/xbps/lock")).unwrap();
    at_work.lock().unwrap();
    let cleaned = system.clears(&Leftovers::default());
    assert_eq!((cleaned.downloads, cleaned.bytes), (0, 0));
    assert!(system.at("var/cache/xbps/mesa-2_1.x86_64.xbps").exists());
    let [why] = cleaned.problems.as_slice() else {
        panic!("one reason: {:?}", cleaned.problems);
    };
    assert!(why.contains("XBPS is at work"), "{why}");

    drop(at_work);
    wait_until(|| system.clears(&Leftovers::default()).downloads == 1);
}

type Spoil<'a> = &'a dyn Fn(&StandIn);

#[test]
fn what_cannot_be_told_keeps_every_package_and_says_so() {
    let is_root = crowbar_ipc::peer::current_euid() == 0;
    let closed = |path: &'static str, mode| {
        move |system: &StandIn| {
            fs::set_permissions(system.at(path), fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    let gone = |path: &'static str| move |system: &StandIn| fs::remove_file(system.at(path)).unwrap();
    let cases: [(Spoil<'_>, &str, &[&str]); 3] = [
        (&closed("usr/local", 0), "/usr/local", &["6.18.60_1"]),
        (&gone("proc/sys/kernel/osrelease"), "No kernel and no package", &[]),
        (&gone("boot/grub/crowbar-system.cfg"), "", &[]),
    ];
    for (spoil, why, kernels) in cases {
        if why == "/usr/local" && is_root {
            continue;
        }
        let system = StandIn::new();
        system.unneeded("nss", &["/usr/lib/libnss3.so"]);
        system.kernel("6.18.60_1");
        system.kernel("6.18.61_1");
        spoil(&system);
        let goes = system.leftovers(&[]);
        assert_eq!(goes.kernels, kernels, "{why}");
        if why.is_empty() {
            assert_eq!(packages_in(&goes), named(&["nss"]));
            continue;
        }
        assert!(goes.packages.is_empty(), "{why}");
        assert_eq!(goes.problems.len(), 1);
        assert!(goes.problems[0].contains(why), "{:?}", goes.problems);
        assert_eq!(system.clears(&goes).problems, goes.problems);
        closed("usr/local", 0o755)(&system);
    }

    let mut system = StandIn::new();
    system.unneeded("nss", &["/usr/lib/libnss3.so"]);
    system.kernel("6.18.60_1");
    system.kernel("6.18.61_1");
    system.hides_the_owners = true;
    let goes = system.leftovers(&[]);
    assert!(goes.packages.is_empty() && goes.kernels.is_empty());
    assert!(
        goes.problems[0].starts_with("No kernel and no package"),
        "{:?}",
        goes.problems
    );
}

fn kernel_package(system: &StandIn, name: &str, version: &str, is_chosen: bool) {
    system.package(name, version, &[&format!("/boot/vmlinuz-{version}")], &[], is_chosen);
}

#[test]
fn a_kernel_goes_with_its_package_and_one_that_stays_keeps_its_own() {
    let system = StandIn::new();
    for version in ["6.12.30_1", "6.18.60_1", "6.18.69_1", "6.19.1_1"] {
        system.kernel(version);
    }
    kernel_package(&system, "linux6.12", "6.12.30_1", false);
    kernel_package(&system, "linux6.18", "6.18.70_1", false);
    kernel_package(&system, "linux6.19", "6.19.1_1", true);
    for (name, version) in [("linux6.12-headers", "6.12.30_1"), ("linux6.18-headers", "6.18.70_1")] {
        let file = format!("/usr/src/kernel-headers-{version}/Makefile");
        system.write(&file, "0123456789");
        system.package(name, version, &[&file], &[], false);
    }

    let goes = system.leftovers(&[]);
    assert_eq!(goes.kernels, ["6.12.30_1", "6.18.60_1"]);
    assert_eq!(packages_in(&goes), named(&["linux6.12", "linux6.12-headers"]));
    let cleaned = system.clears(&goes);
    assert_eq!(cleaned.kernels, ["6.12.30_1", "6.18.60_1"]);
    assert_eq!(cleaned.bytes, 7 * 10, "a kernel and its package count once");
    assert_eq!(
        system.ran(),
        [
            "/usr/bin/xbps-remove -y -- linux6.12 linux6.12-headers",
            "/usr/bin/vkpurge rm 6.12.30_1 6.18.60_1"
        ]
    );
    for stays in ["6.18.69_1", "6.18.70_1", "6.19.1_1"] {
        assert!(system.at(&format!("boot/vmlinuz-{stays}")).exists(), "{stays}");
    }

    let system = StandIn::new();
    system.kernel("6.12.30_1");
    system.kernel("6.18.69_1");
    kernel_package(&system, "linux6.12", "6.12.30_1", false);
    let asked = system.leftovers(&[]);
    system.kernel("6.12.31_1");
    kernel_package(&system, "linux6.12", "6.12.31_1", false);
    let goes = system.clean_up().leftovers(&BTreeSet::new(), Some(&asked));
    let cleaned = system.clears(&goes);
    assert!(cleaned.packages.is_empty(), "it is of a kernel no ask showed");
    assert_eq!(cleaned.kernels, ["6.12.30_1"]);
    assert!(system.at("boot/vmlinuz-6.12.31_1").exists(), "no ask showed it");

    let system = StandIn::new();
    system.kernel("6.12.30_1");
    system.kernel("6.18.69_1");
    kernel_package(&system, "linux6.12", "6.12.30_1", true);
    system.package(
        "linux6.12-headers",
        "6.12.30_1",
        &["/usr/src/kernel-headers-6.12.30_1/Makefile"],
        &[],
        false,
    );
    assert_eq!(system.leftovers(&[]), Leftovers::default());
}

#[test]
fn a_package_of_a_kernel_that_stays_stays_whatever_its_version_is_called() {
    let mainline = "6.19.0-rc3_1";
    for (running, boots) in [(mainline, mainline), ("6.18.70_1", mainline), (mainline, "6.18.70_1")] {
        let system = StandIn::new();
        system.kernel(mainline);
        for version in ["6.18.60_1", "6.18.69_1"] {
            system.kernel(version);
        }
        let holds = |name: &str, files: &[&str]| system.package(name, "6.19rc3_1", files, &[], false);
        holds("linux-mainline", &[&format!("/boot/vmlinuz-{mainline}")]);
        holds(
            "linux-mainline-headers",
            &[&format!("/usr/src/kernel-headers-{mainline}/Makefile")],
        );
        system.runs(running);
        system.boots(boots);
        let goes = system.leftovers(&[]);
        assert!(goes.packages.is_empty(), "{running} {boots}: {goes:?}");
        assert!(!goes.kernels.contains(&mainline.to_string()));
        system.clears(&goes);
        assert!(system.at(&format!("boot/initramfs-{mainline}.img")).exists());
    }
}

#[test]
fn what_does_not_go_is_a_problem_and_the_rest_still_goes() {
    let mut system = StandIn::new();
    system.refuses_to_remove = true;
    system.unneeded("nss", &["/usr/lib/libnss3.so"]);
    system.kernel("6.18.60_1");
    system.kernel("6.18.69_1");
    let mut goes = system.leftovers(&[]);
    goes.kernels.push("6.18.70_1".into());
    let cleaned = system.clears(&goes);
    assert!(cleaned.packages.is_empty());
    assert_eq!(cleaned.kernels, ["6.18.60_1"]);
    assert_eq!(cleaned.problems, ["xbps-remove (exit status: 19)"]);
    assert!(
        system.at("boot/vmlinuz-6.18.70_1").exists(),
        "the running kernel stays whatever is asked"
    );
}

#[test]
fn every_download_goes_and_nothing_else_in_the_folder_or_beyond_a_link() {
    let system = StandIn::new();
    for (name, text) in [
        ("tree-2_1.x86_64.xbps", "1234"),
        ("tree-2_1.x86_64.xbps.sig2", "12"),
        ("mesa-2_1.x86_64.xbps.part", "1"),
        ("notes.txt", "mine"),
    ] {
        system.write(&format!("var/cache/xbps/{name}"), text);
    }
    system.write("precious.xbps", "kept");
    symlink(system.at("precious.xbps"), system.at("var/cache/xbps/link.xbps")).unwrap();
    fs::create_dir(system.at("var/cache/xbps/folder.xbps")).unwrap();
    let cleaned = system.clears(&Leftovers::default());
    assert_eq!((cleaned.downloads, cleaned.bytes), (3, 7));
    assert!(cleaned.problems.is_empty());
    let mut left: Vec<_> = fs::read_dir(system.at("var/cache/xbps"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["folder.xbps", "link.xbps", "notes.txt"]);
    assert!(system.at("precious.xbps").exists());

    system.write("var/cache/xbps/tree-3_1.x86_64.xbps", "1234");
    fs::set_permissions(system.at("var/cache/xbps"), fs::Permissions::from_mode(0o777)).unwrap();
    let cleaned = system.clears(&Leftovers::default());
    assert_eq!(cleaned.downloads, 0);
    assert!(
        cleaned.problems[0].contains("root alone writes to"),
        "{:?}",
        cleaned.problems
    );

    fs::remove_dir_all(system.at("var/cache")).unwrap();
    assert_eq!(system.clears(&Leftovers::default()), Default::default());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn a_package_goes_only_when_nothing_that_stays_uses_it_and_a_second_look_only_takes_away(
        needs in prop::collection::btree_map(
            "[a-h]",
            (any::<bool>(), prop::collection::vec("[a-h]", 0..3)),
            1..8,
        ),
        programs in prop::collection::vec("[a-h]", 0..3),
        keep in prop::collection::btree_set("[a-h]", 0..3),
        keep_more in prop::collection::btree_set("[a-h]", 0..3),
        arrives in prop::option::of("[a-h]"),
    ) {
        let system = StandIn::new();
        for (name, (is_chosen, needs)) in &needs {
            let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
            system.package(name, "1_1", &[&format!("/usr/lib/lib{name}.so.1")], &needs, *is_chosen);
        }
        for (index, uses) in programs.iter().enumerate() {
            system.write(&format!("usr/local/bin/{index}"), &format!("lib{uses}.so.1"));
        }
        let first = system.clean_up().leftovers(&keep, None);
        prop_assert!(first.problems.is_empty());
        let goes = packages_in(&first);
        for name in &goes {
            prop_assert!(!keep.contains(name) && !programs.contains(name) && !needs[name].0);
        }
        for (name, (_, needs)) in needs.iter().filter(|(name, _)| !goes.contains(*name)) {
            prop_assert!(needs.iter().all(|need| !goes.contains(need)), "{name} needs what goes");
        }
        let stays_for_a_reason = |name: &String| {
            keep.contains(name) || programs.contains(name) || needs[name].0
        };
        let mut reasons: BTreeSet<String> = needs.keys().filter(|name| stays_for_a_reason(name)).cloned().collect();
        while let Some(more) = needs
            .iter()
            .filter(|(name, _)| reasons.contains(*name))
            .flat_map(|(_, (_, needs))| needs)
            .find(|need| needs.contains_key(*need) && !reasons.contains(*need))
        {
            reasons.insert(more.clone());
        }
        prop_assert!(needs.keys().all(|name| goes.contains(name) != reasons.contains(name)));

        if let Some(name) = arrives {
            system.package(&name, "2_1", &[&format!("/usr/lib/lib{name}.so.2")], &[], false);
        }
        let keep: BTreeSet<String> = keep.union(&keep_more).cloned().collect();
        let second = system.clean_up().leftovers(&keep, Some(&first));
        let still_goes = packages_in(&second);
        prop_assert!(still_goes.is_subset(&goes));
        prop_assert!(still_goes.is_disjoint(&keep));
        let cleaned = system.clears(&second);
        prop_assert!(cleaned.problems.is_empty(), "{:?}", cleaned.problems);
        prop_assert_eq!(cleaned.packages.into_iter().collect::<BTreeSet<_>>(), still_goes);
    }
}

pub(super) fn runs(program: &str, args: &[&str]) {
    let output = Command::new(program).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn has_xbps_and_is_root() -> bool {
    Path::new("/usr/bin/xbps-create").exists() && crowbar_ipc::peer::current_euid() == 0
}

pub(super) fn publish(repo: &Path, packages: &[(&str, &str, &[&str])]) {
    let mut archives = Vec::new();
    for (name, file, more) in packages {
        let tree = repo.join(name);
        fs::create_dir_all(&tree).unwrap();
        if !file.is_empty() {
            let path = tree.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![b'-'; 5000]).unwrap();
        }
        let identifier = if name.contains('_') {
            (*name).to_string()
        } else {
            format!("{name}-1.0_1")
        };
        let output = Command::new("/usr/bin/xbps-create")
            .current_dir(repo)
            .args(["-A", "noarch", "-n", &identifier, "-s", "test"])
            .args(*more)
            .arg(&tree)
            .status();
        assert!(output.unwrap().success());
        let archive = repo.join(format!("{identifier}.noarch.xbps"));
        archives.push(archive.to_str().unwrap().to_string());
    }
    let archives: Vec<&str> = archives.iter().map(String::as_str).collect();
    runs("/usr/bin/xbps-rindex", &[&["-a"][..], &archives].concat());
}

#[test]
fn xbps_itself_agrees_on_what_goes() {
    if !has_xbps_and_is_root() {
        return;
    }
    let system = StandIn::new();
    let (root, repo) = (system.root.path().to_str().unwrap(), tempfile::tempdir().unwrap());
    let packages: [(&str, &str, &[&str]); 10] = [
        ("base", "usr/bin/base", &["-D", "libneeded>=0"]),
        ("libneeded", "usr/lib/libneeded.so.1", &[]),
        ("libused", "usr/lib/libused.so.1", &["-D", "libdeep>=0"]),
        ("libdeep", "usr/lib/libdeep.so.1", &[]),
        ("libunused", "usr/lib/libunused.so.1", &["-D", "libbelow>=0"]),
        ("libbelow", "usr/lib/libbelow.so.1", &[]),
        (
            "tool",
            "usr/bin/tool-real",
            &["--alternatives", "tool:tool:/usr/bin/tool-real"],
        ),
        ("linux6.12", "boot/vmlinuz-6.12.30_1", &["--preserve"]),
        ("firmware", "usr/lib/firmware/card.bin", &[]),
        ("metapackage", "", &[]),
    ];
    publish(repo.path(), &packages);
    let names = [
        "base",
        "libused",
        "libunused",
        "tool",
        "linux6.12",
        "firmware",
        "metapackage",
    ];
    let repo_path = repo.path().to_str().unwrap();
    runs(
        "/usr/bin/xbps-install",
        &[&["-r", root, "-i", "-R", repo_path, "-y"][..], &names].concat(),
    );
    runs(
        "/usr/bin/xbps-pkgdb",
        &[&["-r", root, "-m", "auto"][..], &names[1..]].concat(),
    );
    system.write("usr/local/bin/crowbar", "libused.so.1");
    system.write("usr/local/bin/script", "#!/bin/sh\nexec tool\n");
    system.write("etc/ld.so.cache", "libunused.so.1 libbelow.so.1");
    system.write("boot/initramfs-6.12.30_1.img", "0123456789");
    system.kernel("6.18.69_1");

    let tools = SystemTools { root: root.into() };
    let clean_up = CleanUp {
        root: system.root.path(),
        tools: &tools,
    };
    let goes = clean_up.leftovers(&BTreeSet::new(), None);
    assert_eq!(goes.problems, [""; 0]);
    let told: Vec<_> = goes
        .packages
        .iter()
        .map(|package| (package.name.as_str(), package.version.as_str(), package.bytes))
        .collect();
    assert_eq!(
        told,
        [
            ("libbelow", "1.0_1", 5000),
            ("libunused", "1.0_1", 5000),
            ("linux6.12", "1.0_1", 0)
        ]
    );
    let removed = tools.would_remove(&["libused", "libdeep"]);
    assert!(removed.is_ok(), "{removed:?}");
    assert!(
        tools
            .would_remove(&["libneeded"])
            .unwrap_err()
            .contains("breaks installed")
    );
    let names: Vec<&str> = told.iter().map(|(name, ..)| *name).collect();
    runs(
        "/usr/bin/xbps-remove",
        &[&["-r", root, "-y", "--"][..], &names].concat(),
    );
    let there = tools.query(&["-l"]).unwrap().unwrap();
    let there: BTreeSet<&str> = there
        .lines()
        .filter_map(|line| Some(split_package(line.split_whitespace().nth(1)?)?.0))
        .collect();
    assert_eq!(
        there,
        BTreeSet::from([
            "base",
            "firmware",
            "libdeep",
            "libneeded",
            "libused",
            "metapackage",
            "tool"
        ])
    );
    assert!(
        system.at("boot/vmlinuz-6.12.30_1").exists(),
        "a kernel outlives its package"
    );
}
