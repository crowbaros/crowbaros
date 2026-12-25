use super::super::*;
use crate::test_clock::wait_for_a_later_time;
use rustix::io::Errno;
use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::io::{Seek, copy};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::process::Command;
use tempfile::TempDir;

pub(super) type Fingerprint = BTreeMap<PathBuf, (u32, u64, (i64, i64), Vec<u8>)>;

pub(super) struct Fixture {
    pub(super) dir: TempDir,
    pub(super) copies: SystemCopies,
}

pub(super) fn scratch() -> TempDir {
    tempfile::Builder::new().prefix("system-copy-").tempdir().unwrap()
}

pub(super) fn sharing_or_bytes(to: &File, from: &File) -> rustix::io::Result<()> {
    match ioctl_ficlone(to, from) {
        Err(Errno::OPNOTSUPP | Errno::XDEV | Errno::NOTTY | Errno::NOSYS | Errno::INVAL) => {
            let (mut to, mut from) = (to, from);
            from.rewind().unwrap();
            copy(&mut from, &mut to).unwrap();
            Ok(())
        }
        other => other,
    }
}

pub(super) fn put(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let is_new = !path.exists();
    if !is_new {
        wait_for_a_later_time(&path);
    }
    fs::write(&path, text).unwrap();
    if is_new {
        set_mode(path, 0o644);
    }
}

pub(super) fn set_mode(path: impl AsRef<Path>, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

pub(super) fn fingerprint(root: &Path) -> Fingerprint {
    fn visit(root: &Path, folder: &Path, found: &mut Fingerprint) {
        for entry in fs::read_dir(folder).into_iter().flatten() {
            let path = entry.unwrap().path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            let bytes = if meta.is_symlink() {
                fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes()
            } else if meta.is_file() {
                fs::read(&path).unwrap_or_default()
            } else {
                Vec::new()
            };
            let changed = (meta.ctime(), meta.ctime_nsec());
            let below = path.strip_prefix(root).unwrap().to_owned();
            found.insert(below, (meta.mode(), meta.ino(), changed, bytes));
            if meta.is_dir() {
                visit(root, &path, found);
            }
        }
    }
    let mut found = Fingerprint::new();
    visit(root, root, &mut found);
    found
}

impl Fixture {
    pub(super) fn new() -> Self {
        let dir = scratch();
        let system = dir.path().join("system");
        for folder in ["boot", "home", "proc", "root", "run", "tmp", "usr/bin", "var/log"] {
            fs::create_dir_all(system.join(folder)).unwrap();
        }
        symlink("usr/bin", system.join("bin")).unwrap();
        put(&system, "etc/motd", "welcome\n");
        put(&system, "etc/hosts", "127.0.0.1 localhost\n");
        put(&system, "etc/conf.d/limits", "open 10\nshut 20\n");
        put(&system, "etc/passwd", "root:x:0:0:root:/root:/bin/sh\n");
        put(&system, "etc/cache.bin", [0, 159, 146, 150]);
        put(&system, "usr/share/doc", "read me\n");
        put(&system, "home/person/letter", "private\n");
        put(&system, "run/socket", "");
        put(&system, "boot/kernel", "image");
        put(&system, "var/log/messages", "a log\n");
        put(&system, "var/cache/xbps/app.xbps", "a package");
        put(&system, "var/lib/state", "1\n");
        put(dir.path(), "outside/kept", "kept\n");
        let copies = SystemCopies {
            system,
            store: dir.path().join("store"),
            bwrap: isolation::bwrap,
            share: sharing_or_bytes,
            caller: Caller::Person,
        };
        Self { dir, copies }
    }

    pub(super) fn with_programs() -> Self {
        let made = Self::new();
        let install = |from: &Path| {
            let to = made.copies.system.join(from.strip_prefix("/").unwrap());
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(from, &to).unwrap();
        };
        for program in ["cat", "chmod", "chroot", "mkdir", "rm", "setsid", "sh", "sleep"] {
            let found = ["/usr/bin", "/bin", "/usr/sbin"]
                .iter()
                .map(|folder| Path::new(folder).join(program))
                .find(|path| path.exists())
                .unwrap_or_else(|| panic!("these tests need {program}"));
            let to = made.copies.system.join("usr/bin").join(program);
            fs::copy(&found, to).unwrap();
            let needs = Command::new("ldd").arg(&found).output().unwrap().stdout;
            String::from_utf8(needs)
                .unwrap()
                .split_whitespace()
                .filter(|word| word.starts_with('/'))
                .for_each(|library| install(Path::new(library)));
        }
        let system = made.system();
        fs::create_dir_all(system.join("cell/etc")).unwrap();
        let whole = ["usr", "bin", "lib", "lib64"].map(|name| system.join(name));
        let copied = Command::new("cp")
            .arg("-a")
            .args(whole.iter().filter(|folder| folder.exists()))
            .arg(system.join("cell"))
            .status()
            .unwrap();
        assert!(copied.success());
        made
    }

    pub(super) fn system(&self) -> &Path {
        &self.copies.system
    }

    pub(super) fn thread(&self, thread: &str) -> SystemCopies {
        SystemCopies {
            caller: Caller::Thread(thread.into()),
            ..self.copies.clone()
        }
    }

    pub(super) fn create(&self) -> String {
        self.copies.create(&|| false).unwrap().id
    }

    pub(super) fn root_of(&self, id: &str) -> PathBuf {
        self.copies.store.join(id).join(ROOT)
    }

    pub(super) fn changes(&self, id: &str) -> SystemCopyChanges {
        changes(&self.copies, id).unwrap()
    }

    pub(super) fn left_in_store(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(&self.copies.store)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "lock")
            .collect();
        names.sort();
        names
    }
}

pub(super) fn changes(copies: &SystemCopies, id: &str) -> Result<SystemCopyChanges, ActionError> {
    copies.changes(&SystemCopyChangesArgs { id: id.into(), from: 0 }, &|| false)
}

pub(super) fn discard(copies: &SystemCopies, id: &str) -> Result<SystemCopyDiscarded, ActionError> {
    copies.discard(&SystemCopyDiscardArgs { id: id.into() }, &|| false)
}
