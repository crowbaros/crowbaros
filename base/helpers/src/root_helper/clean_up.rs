//! What an update leaves behind and may remove: packages nothing uses, old
//! kernels, and downloaded package files.
//!
//! It is worked out twice, for the ask and again once the apps are in place,
//! and the second time only among what the ask showed.

use crate::boot_kernel::{self, Kernels};
use crate::sys;
use crowbar_ipc::package_use::{PackageFiles, UseSearch, read_packages, split_package};
use crowbar_ipc::root_helper::{ActRow, ActWords, CleanedUp, OutputStream, SERVICE_DIR};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const FOLDERS_OF_OTHER_PROGRAMS: [&str; 2] = ["/usr/local", "/etc"];
const CACHE_OF_EVERY_INSTALLED_LIBRARY: &str = "/etc/ld.so.cache";
const DOWNLOADS: &str = "var/cache/xbps";
const LOCK_OF_XBPS: &str = "var/db/xbps/lock";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UnusedPackage {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Leftovers {
    pub(super) kernels: Vec<String>,
    pub(super) packages: Vec<UnusedPackage>,
    pub(super) problems: Vec<String>,
}

impl Leftovers {
    pub(super) fn words(&self) -> ActWords {
        let packages: Vec<&str> = self.packages.iter().map(|package| package.name.as_str()).collect();
        let mut rows: Vec<ActRow> = [
            ("Old kernels", self.kernels.join(" ")),
            ("Unused packages", packages.join(" ")),
        ]
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(label, names)| ActRow::machine(label, names))
        .collect();
        rows.push(ActRow::words(
            "Downloads",
            format!("Every package file in /{DOWNLOADS}"),
        ));
        ActWords {
            title: "Clean up".into(),
            sentence: Some("Runs only when the software above was updated.".into()),
            rows,
        }
    }

    fn names(&self, package: &str) -> bool {
        self.packages.iter().any(|unused| unused.name == package)
    }
}

pub(super) trait Tools: Sync {
    fn query(&self, args: &[&str]) -> Result<String, String>;
    fn would_remove(&self, packages: &[&str]) -> Result<String, String>;
    fn run(
        &self,
        program: &str,
        args: Vec<String>,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<(), String>;
}

pub(super) struct CleanUp<'a> {
    pub(super) root: &'a Path,
    pub(super) tools: &'a dyn Tools,
}

impl CleanUp<'_> {
    pub(super) fn leftovers(&self, keep: &BTreeSet<String>, asked: Option<&Leftovers>) -> Leftovers {
        let mut found = Leftovers::default();
        let Kernels { old, stay } = match boot_kernel::kernels(self.root) {
            Ok(kernels) => kernels,
            Err(e) => {
                found.problems.push(format!(
                    "Which kernels are old could not be told, so no kernel and no package was removed: {e}"
                ));
                return found;
            }
        };
        match self.unused(&stay, keep, asked) {
            Ok(unused) => found.packages = unused,
            Err(why) => found.problems.push(format!(
                "Which packages nothing uses could not be told, so none was removed: {why}"
            )),
        }
        match self.kernels_of_packages() {
            Ok(owners) => {
                found.kernels = old
                    .into_iter()
                    .filter(|version| owners.get(version).is_none_or(|package| found.names(package)))
                    .filter(|version| asked.is_none_or(|asked| asked.kernels.contains(version)))
                    .collect();
            }
            Err(why) => found.problems.push(format!(
                "Which kernels a package still holds could not be told, so none was removed: {why}"
            )),
        }
        found
    }

    fn unused(
        &self,
        kernels: &BTreeSet<String>,
        keep: &BTreeSet<String>,
        asked: Option<&Leftovers>,
    ) -> Result<Vec<UnusedPackage>, String> {
        let not_needed = self.tools.query(&["-O"])?;
        let versions: BTreeMap<&str, &str> = not_needed
            .lines()
            .filter_map(split_package)
            .filter(|(name, version)| {
                !keep.contains(*name) && !kernels.contains(*version) && asked.is_none_or(|asked| asked.names(name))
            })
            .collect();
        if versions.is_empty() {
            return Ok(Vec::new());
        }
        let names: Vec<String> = versions.keys().map(ToString::to_string).collect();
        let files = read_packages(&names, &|args: &[&str]| self.tools.query(args))?;
        let mut used = self.with_a_service_on(&files)?;
        let mut search = UseSearch::new(&files);
        for folder in FOLDERS_OF_OTHER_PROGRAMS {
            search
                .tree(self.root, Path::new(folder), &[CACHE_OF_EVERY_INSTALLED_LIBRARY])
                .map_err(|e| e.to_string())?;
        }
        used.extend(search.used());
        let mut goes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in names.into_iter().filter(|name| !used.contains(name)) {
            let needed_by = self.tools.query(&["-X", &name])?;
            let needed_by = needed_by
                .lines()
                .map(|line| split_package(line).map_or(line, |(name, _)| name).to_string())
                .collect();
            goes.insert(name, needed_by);
        }
        while let Some(needed) = goes
            .iter()
            .find(|(_, needed_by)| needed_by.iter().any(|by| !goes.contains_key(by)))
            .map(|(name, _)| name.clone())
        {
            goes.remove(&needed);
        }
        if goes.is_empty() {
            return Ok(Vec::new());
        }
        let removed = self
            .tools
            .would_remove(&goes.keys().map(String::as_str).collect::<Vec<_>>())?;
        let bytes: BTreeMap<&str, u64> = removed
            .lines()
            .filter_map(|line| {
                let (name, _) = split_package(line.split_whitespace().next()?)?;
                Some((name, line.split_whitespace().nth_back(1)?.parse().ok()?))
            })
            .collect();
        Ok(goes
            .into_keys()
            .map(|name| UnusedPackage {
                version: versions[name.as_str()].to_string(),
                bytes: bytes.get(name.as_str()).copied().unwrap_or(0),
                name,
            })
            .collect())
    }

    fn with_a_service_on(&self, files: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, String> {
        let failed = |e: io::Error| format!("{SERVICE_DIR}: {e}");
        let mut on = Vec::new();
        for entry in fs::read_dir(self.root.join(SERVICE_DIR.trim_start_matches('/'))).map_err(failed)? {
            let link = entry.map_err(failed)?.path();
            let service = fs::read_link(&link).unwrap_or(link);
            on.extend(service.file_name().map(|name| name.to_string_lossy().into_owned()));
        }
        Ok(files
            .iter()
            .filter(|(_, files)| on.iter().any(|name| files.holds_beneath(&format!("/etc/sv/{name}"))))
            .map(|(name, _)| name.clone())
            .collect())
    }

    fn kernels_of_packages(&self) -> Result<BTreeMap<String, String>, String> {
        let owned = self.tools.query(&["-o", "/boot/vmlinuz-*"])?;
        Ok(owned
            .lines()
            .filter_map(|line| {
                let (package, path) = line.split_once(": ")?;
                let version = path.strip_prefix("/boot/vmlinuz-")?.split_whitespace().next()?;
                Some((version.to_string(), split_package(package)?.0.to_string()))
            })
            .collect())
    }

    pub(super) fn clear(&self, goes: &Leftovers, on_output: &mut dyn FnMut(OutputStream, &str)) -> CleanedUp {
        let mut done = CleanedUp {
            problems: goes.problems.clone(),
            ..CleanedUp::default()
        };
        let kernels: Vec<(&String, u64)> = goes
            .kernels
            .iter()
            .map(|version| (version, self.held_by_kernel(version)))
            .collect();
        self.clear_packages(goes, &mut done, on_output);
        self.clear_kernels(kernels, &mut done, on_output);
        self.clear_downloads(&mut done);
        if !done.packages.is_empty() || !done.kernels.is_empty() {
            let settled = boot_kernel::after_packages(self.root, false, &mut |text| {
                on_output(OutputStream::Stdout, text);
            });
            done.problems.extend(settled.err());
        }
        done
    }

    fn clear_packages(&self, goes: &Leftovers, done: &mut CleanedUp, on_output: &mut dyn FnMut(OutputStream, &str)) {
        if goes.packages.is_empty() {
            return;
        }
        let names = goes.packages.iter().map(|package| package.name.clone());
        let args = ["-y", "--"].map(String::from).into_iter().chain(names).collect();
        let ran = self.tools.run("/usr/bin/xbps-remove", args, on_output);
        let there = self.tools.query(&["-l"]);
        for package in &goes.packages {
            let identifier = format!("{}-{}", package.name, package.version);
            let is_gone = match &there {
                Ok(there) => !there
                    .lines()
                    .any(|line| line.split_whitespace().nth(1) == Some(&identifier)),
                Err(_) => ran.is_ok(),
            };
            if !is_gone {
                continue;
            }
            done.packages.push(package.name.clone());
            let leaves_its_kernel = self.has_kernel(&package.version);
            if !leaves_its_kernel {
                done.bytes += package.bytes;
            }
        }
        if let Err(why) = ran {
            done.problems.push(why);
        }
    }

    fn held_by_kernel(&self, version: &str) -> u64 {
        kernel_files(version)
            .iter()
            .map(|path| held(&self.root.join(path)))
            .sum()
    }

    fn clear_kernels(
        &self,
        mut goes: Vec<(&String, u64)>,
        done: &mut CleanedUp,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) {
        let old = boot_kernel::kernels(self.root).map_or_default(|kernels| kernels.old);
        goes.retain(|(version, _)| old.contains(version));
        if goes.is_empty() {
            return;
        }
        let args = std::iter::once("rm".to_string())
            .chain(goes.iter().map(|(version, _)| (*version).clone()))
            .collect();
        if let Err(why) = self.tools.run("/usr/bin/vkpurge", args, on_output) {
            done.problems.push(why);
        }
        for (version, bytes) in goes {
            if self.has_kernel(version) {
                done.problems.push(format!("Kernel {version} was not removed."));
            } else {
                done.kernels.push(version.clone());
                done.bytes += bytes;
            }
        }
    }

    fn has_kernel(&self, version: &str) -> bool {
        self.root.join(format!("boot/vmlinuz-{version}")).exists()
    }

    fn lock_xbps(&self) -> io::Result<File> {
        let failed = |why: String| io::Error::other(format!("/{LOCK_OF_XBPS}: {why}"));
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o644)
            .open(self.root.join(LOCK_OF_XBPS))
            .map_err(|e| failed(e.to_string()))?;
        match lock.try_lock() {
            Ok(()) => Ok(lock),
            Err(TryLockError::WouldBlock) => Err(io::Error::other(
                "XBPS is at work for something else, which may need them",
            )),
            Err(TryLockError::Error(e)) => Err(failed(e.to_string())),
        }
    }

    fn clear_downloads(&self, done: &mut CleanedUp) {
        let folder = self.root.join(DOWNLOADS);
        let cleared = roots_own_folder(&folder).and_then(|()| {
            let _alone = self.lock_xbps()?;
            for entry in fs::read_dir(&folder)? {
                let path = entry?.path();
                let meta = fs::symlink_metadata(&path)?;
                if meta.is_file() && is_a_download(&path) {
                    fs::remove_file(&path)?;
                    done.downloads += 1;
                    done.bytes += meta.len();
                }
            }
            Ok(())
        });
        match cleared {
            Err(e) if e.kind() != io::ErrorKind::NotFound => done
                .problems
                .push(format!("Not every download was cleared: /{DOWNLOADS}: {e}")),
            _ => {}
        }
    }
}

fn roots_own_folder(folder: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(folder)?;
    if meta.is_dir() && meta.uid() == sys::uid() && meta.permissions().mode() & 0o022 == 0 {
        return Ok(());
    }
    Err(io::Error::other("it is not a folder that root alone writes to"))
}

fn is_a_download(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.strip_suffix(".part").unwrap_or(&name);
    name.strip_suffix(".sig2").unwrap_or(name).ends_with(".xbps")
}

fn kernel_files(version: &str) -> [String; 8] {
    [
        format!("boot/config-{version}"),
        format!("boot/System.map-{version}"),
        format!("boot/vmlinuz-{version}"),
        format!("boot/initramfs-{version}.img"),
        format!("boot/dtbs/dtbs-{version}"),
        format!("usr/lib/modules/{version}"),
        format!("usr/src/kernel-headers-{version}"),
        format!("usr/lib/debug/usr/lib/modules/{version}"),
    ]
}

fn held(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path).map_or(0, |entries| {
        entries.filter_map(Result::ok).map(|entry| held(&entry.path())).sum()
    })
}
