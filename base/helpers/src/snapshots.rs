//! The only writable targets are named children of Base's private Btrfs store.
use serde::Serialize;
use std::collections::HashMap;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const TOP: &str = "/run/crowbar-storage/top";
const STORE: &str = ".crowbar-store";
const LIMIT: usize = 128;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn label(s: &str) -> bool {
    crowbar_ipc::root_helper::is_valid_snapshot_label(s)
}

fn root_label(path: &str) -> Result<&str> {
    let (number, name) = path
        .strip_prefix("/.crowbar-store/roots/")
        .and_then(|s| s.split_once('-'))
        .ok_or("Unrecognized system subvolume")?;
    if !number.bytes().all(|c| c.is_ascii_digit())
        || number.parse::<usize>().ok().is_none_or(|n| n >= LIMIT)
        || !label(name)
    {
        return Err("Invalid system subvolume name".into());
    }
    Ok(name)
}

fn command(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/usr/sbin")
        .output()?;
    if !out.status.success() {
        return Err(format!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim()).into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().into())
}

fn path(p: &Path) -> Result<&str> {
    p.to_str().ok_or_else(|| "Invalid store path".into())
}

fn same(a: &Path, b: &Path) -> Result<bool> {
    let a = fs::metadata(a)?;
    let b = fs::metadata(b)?;
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

fn layout() -> Result<(PathBuf, String)> {
    let top = Path::new(TOP);
    let store = top.join(STORE);
    let root = command("/usr/bin/findmnt", &["-n", "-o", "FSROOT", "--mountpoint", "/"])?;
    if root != "/" {
        root_label(&root)?;
    }
    let backing = top.join(root.trim_start_matches('/'));
    let home = store.join("home");
    let store_meta = fs::symlink_metadata(&store)?;
    if command("/usr/bin/findmnt", &["-n", "-o", "FSTYPE,FSROOT", "--mountpoint", TOP])?
        .split_whitespace()
        .collect::<Vec<_>>()
        != ["btrfs", "/"]
        || !store_meta.is_dir()
        || store_meta.ino() != 256
        || store_meta.uid() != 0
        || store_meta.mode() & 0o077 != 0
        || !same(Path::new("/"), &backing)?
        || !same(Path::new("/home"), &home)?
        || fs::metadata(&home)?.ino() != 256
        || fs::metadata(&home)?.dev() == fs::metadata("/")?.dev()
        || !fs::symlink_metadata(backing.join("home"))?.is_dir()
        || fs::read_dir(backing.join("home"))?.next().is_some()
        || top.join(".crowbar-factory-home.tar").try_exists()?
    {
        return Err("Cannot verify the permanent home and the empty system mountpoint".into());
    }
    Ok((store, root))
}

#[derive(Serialize)]
struct Snapshot {
    label: String,
    created: String,
    exclusive_bytes: Option<u64>,
}

fn metadata(text: &str) -> Result<(u64, String)> {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.trim_start().strip_prefix(key))
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    Ok((
        field("Subvolume ID:").ok_or("Missing subvolume ID")?.parse()?,
        field("Creation time:").ok_or("Missing creation time")?.to_owned(),
    ))
}

fn readonly(p: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(p)?;
    if !meta.is_dir()
        || meta.ino() != 256
        || command("/usr/bin/btrfs", &["property", "get", "-ts", path(p)?, "ro"])? != "ro=true"
    {
        return Err("Expected a read-only system snapshot".into());
    }
    Ok(())
}

fn exclusive_sizes(store: &Path) -> Result<HashMap<u64, u64>> {
    let out = Command::new("/usr/bin/btrfs")
        .args(["qgroup", "show", "--raw", path(store)?])
        .env_clear()
        .env("LC_ALL", "C")
        .output()?;
    // During quota rescan Btrfs warns that the counters are inconsistent.
    if !out.status.success() || !out.stderr.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(String::from_utf8(out.stdout)?
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let id = cols.next()?.strip_prefix("0/")?.parse().ok()?;
            cols.next()?;
            Some((id, cols.next()?.parse().ok()?))
        })
        .collect())
}

fn selected(store: &Path) -> Result<Option<String>> {
    let text = match fs::read_to_string(store.join("selected.cfg")) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let selection = text
        .strip_prefix("set crowbar_path=")
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or("Invalid boot selection")?;
    root_label(selection)?;
    Ok(Some(selection.into()))
}

fn collect_inventory(store: &Path, pending: Option<&str>) -> Result<serde_json::Value> {
    let sizes = exclusive_sizes(store)?;
    let mut snapshots = Vec::new();
    for entry in fs::read_dir(store.join("snapshots"))? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| "Invalid snapshot label")?;
        if !label(&name) || snapshots.len() >= LIMIT {
            return Err("Invalid snapshot inventory".into());
        }
        let p = entry.path();
        readonly(&p)?;
        let (id, created) = metadata(&command("/usr/bin/btrfs", &["subvolume", "show", path(&p)?])?)?;
        snapshots.push(Snapshot {
            label: name,
            created,
            exclusive_bytes: sizes.get(&id).copied(),
        });
    }
    snapshots.sort_by(|a, b| b.created.cmp(&a.created).then(a.label.cmp(&b.label)));
    Ok(serde_json::json!({
        "snapshots": snapshots,
        "pending": pending.map(root_label).transpose()?,
    }))
}

/// Read-only system snapshot inventory for the root helper (`snapshots list`),
/// verifying the permanent home and Base's private Btrfs store without writing
/// anything or asking a terminal.
///
/// Uses a shared flock so concurrent readers (such as Studio Settings and a
/// thread calling `crowbar snapshots list`) do not conflict with one another,
/// while still conflicting with exclusive `create`/`rollback` operations.
pub fn list_inventory() -> std::result::Result<serde_json::Value, (crowbar_ipc::root_helper::RootErrorCode, String)> {
    use crowbar_ipc::root_helper::RootErrorCode;

    let (store, running) = layout().map_err(|e| (RootErrorCode::Unavailable, e.to_string()))?;
    let lock = File::open(&store).map_err(|e| (RootErrorCode::IoError, e.to_string()))?;
    lock.try_lock_shared().map_err(|_| {
        (
            RootErrorCode::Conflict,
            "Another snapshot operation is in progress".into(),
        )
    })?;
    let boot = selected(&store).map_err(|e| (RootErrorCode::CorruptState, e.to_string()))?;
    let pending = boot.as_deref().filter(|s| *s != running);
    collect_inventory(&store, pending).map_err(|e| (RootErrorCode::IoError, e.to_string()))
}

fn inventory(store: &Path, pending: Option<&str>) -> Result<()> {
    let out = collect_inventory(store, pending)?;
    println!("{out}");
    Ok(())
}

fn confirm(op: Change, name: &str) -> Result<()> {
    let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    let action = if op == Change::Create {
        "Create read-only system snapshot"
    } else {
        "Restore system at the next boot from snapshot"
    };
    writeln!(
        tty,
        "{action} '{name}'?\nYour home and personal files will stay as they are.\nType yes to confirm, or press Enter to cancel."
    )?;
    tty.flush()?;
    let mut answer = String::new();
    BufReader::new(tty.take(16)).read_line(&mut answer)?;
    if answer != "yes\n" {
        return Err("Cancelled".into());
    }
    Ok(())
}

// An update may have removed the kernel or matching initramfs from the per-root menu.
fn boot_version(menu: &str) -> Result<&str> {
    let version = menu
        .lines()
        .map(str::trim)
        .find_map(|line| {
            line.strip_prefix("linux $crowbar_path/boot/vmlinuz-")?
                .split_whitespace()
                .next()
        })
        .ok_or("Snapshot has no Base kernel entry")?;
    if version.is_empty()
        || version.len() > 128
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
    {
        return Err("Invalid kernel version in snapshot".into());
    }
    let initrd = format!("initrd $crowbar_path/boot/initramfs-{version}.img");
    if !menu.lines().any(|line| line.trim() == initrd) {
        return Err("Snapshot has no matching initramfs entry".into());
    }
    Ok(version)
}

fn stage(store: &Path, p: &Path, name: &str) -> Result<()> {
    readonly(p)?;
    let menu = fs::read_to_string(p.join("boot/grub/crowbar-system.cfg"))?;
    let version = boot_version(&menu)?;
    if !p.join(format!("boot/vmlinuz-{version}")).is_file()
        || !p.join(format!("boot/initramfs-{version}.img")).is_file()
        || fs::read(p.join("etc/runit/core-services/04-crowbar-snapshots.sh"))?
            != include_bytes!("../../system/04-crowbar-snapshots.sh")
        || !fs::symlink_metadata(p.join("home"))?.is_dir()
        || fs::read_dir(p.join("home"))?.next().is_some()
        || !p.join("usr/local/sbin/crowbar-snapshot-mounts").is_file()
    {
        return Err("Snapshot lacks Base's boot configuration or an empty home mountpoint".into());
    }
    let number = fs::read_dir(store.join("roots"))?.count();
    if number >= LIMIT {
        return Err("Restore root limit reached".into());
    }
    let relative = format!("/{STORE}/roots/{number}-{name}");
    let dest = Path::new(TOP).join(relative.trim_start_matches('/'));
    if dest.try_exists()? {
        return Err("Restore root already exists".into());
    }
    command("/usr/bin/btrfs", &["subvolume", "snapshot", path(p)?, path(&dest)?])?;
    // A power loss leaves either the previous selection or a complete clone.
    command("/usr/bin/btrfs", &["filesystem", "sync", path(store)?])?;
    let tmp = store.join("selected.new");
    let mut file = File::create(&tmp)?;
    writeln!(file, "set crowbar_path={relative}")?;
    file.sync_all()?;
    fs::rename(tmp, store.join("selected.cfg"))?;
    File::open(store)?.sync_all()?;
    Ok(())
}

/// A change to Base's snapshot store: making a read-only snapshot of the
/// running system, or staging one to restore at the next boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Create,
    Restore,
}

type ChangeError = (crowbar_ipc::root_helper::RootErrorCode, String);

/// Makes the change, already confirmed, holding the store's exclusive lock.
/// The root helper calls this on Fulcrum's yes; the command line calls it
/// once the person types `yes` at the terminal.
pub fn change(op: Change, name: &str) -> std::result::Result<(), ChangeError> {
    use crowbar_ipc::root_helper::RootErrorCode;
    let io = |e: Box<dyn Error>| (RootErrorCode::IoError, e.to_string());
    let conflict = |m: &str| (RootErrorCode::Conflict, m.to_string());
    if !label(name) {
        return Err((RootErrorCode::InvalidInput, "Invalid snapshot label".into()));
    }
    let (store, running) = layout().map_err(|e| (RootErrorCode::Unavailable, e.to_string()))?;
    let lock = File::open(&store).map_err(|e| io(e.into()))?;
    lock.try_lock()
        .map_err(|_| conflict("Another snapshot operation is in progress"))?;
    let boot = selected(&store).map_err(|e| (RootErrorCode::CorruptState, e.to_string()))?;
    if boot.as_deref().is_some_and(|s| s != running) {
        return Err(conflict("A rollback is already staged for the next boot"));
    }
    let p = store.join("snapshots").join(name);
    match op {
        Change::Restore => {
            if !p.try_exists().map_err(|e| io(e.into()))? {
                return Err((RootErrorCode::InvalidInput, "No snapshot has that label".into()));
            }
            stage(&store, &p, name).map_err(io)
        }
        Change::Create => {
            if p.try_exists().map_err(|e| io(e.into()))? {
                return Err(conflict("That snapshot label already exists"));
            }
            if fs::read_dir(store.join("snapshots")).map_err(|e| io(e.into()))?.count() >= LIMIT {
                return Err(conflict("Snapshot limit reached"));
            }
            let dest = path(&p).map_err(io)?;
            command("/usr/bin/btrfs", &["subvolume", "snapshot", "-r", "/", dest]).map_err(io)?;
            command("/usr/bin/btrfs", &["filesystem", "sync", path(&store).map_err(io)?]).map_err(io)?;
            Ok(())
        }
    }
}

fn run(args: &[String]) -> Result<()> {
    let (op, name) = match args {
        [op] if op == "list" => {
            let (store, running) = layout()?;
            let lock = File::open(&store)?;
            lock.try_lock_shared()
                .map_err(|_| "Another snapshot operation is in progress")?;
            let boot = selected(&store)?;
            let pending = boot.as_deref().filter(|s| *s != running);
            return inventory(&store, pending);
        }
        [op, name] if op == "create" && label(name) => (Change::Create, name.as_str()),
        [op, name] if op == "rollback" && label(name) => (Change::Restore, name.as_str()),
        _ => return Err("Expected list, create LABEL or rollback LABEL with a valid snapshot name".into()),
    };
    confirm(op, name)?;
    change(op, name).map_err(|(_, message)| message.into())
}

pub fn main(args: &[String]) -> std::result::Result<(), String> {
    run(args).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confines_names_and_boot_paths() {
        for bad in [
            "",
            ".",
            "..",
            "../home",
            "etc/passwd",
            "-r",
            "X\n",
            "a b",
            &"a".repeat(49),
        ] {
            assert!(!label(bad));
        }
        assert!(label("Before_update-2"));
        for bad in [
            "/home",
            "/.crowbar-store/roots/0-../home",
            "/.crowbar-store/roots/128-X",
            "/.crowbar-store/roots/-X",
        ] {
            assert!(root_label(bad).is_err());
        }
        assert_eq!(root_label("/.crowbar-store/roots/0-before").unwrap(), "before");
        assert_eq!(
            root_label(&format!("/{STORE}/roots/{}-before", LIMIT - 1)).unwrap(),
            "before"
        );
        assert!(root_label(&format!("/{STORE}/roots/{LIMIT}-before")).is_err());
    }
    #[test]
    fn restore_requires_matching_boot_files_from_the_selected_root() {
        let menu = "linux $crowbar_path/boot/vmlinuz-6.18_1 rootflags=subvol=$crowbar_subvol\ninitrd $crowbar_path/boot/initramfs-6.18_1.img";
        assert_eq!(boot_version(menu).unwrap(), "6.18_1");
        assert!(boot_version(&menu.replace("initramfs-6.18", "initramfs-6.16")).is_err());
        assert!(boot_version(&menu.replace("6.18_1", "../home")).is_err());
    }

    #[test]
    fn reads_btrfs_creation_metadata() {
        let data = "Name: base\n  Creation time: 2026-12-01 12:00:00 +0000\n Subvolume ID: 270\n";
        assert_eq!(metadata(data).unwrap(), (270, "2026-12-01 12:00:00 +0000".into()));
        assert!(metadata("Subvolume ID: 5").is_err());
    }

    #[test]
    fn shared_listing_locks_run_concurrently_and_conflict_with_exclusive_writes() {
        let dir = crate::sys::tests::TempDir::new();
        let reader_a = File::open(&dir.0).unwrap();
        let reader_b = File::open(&dir.0).unwrap();
        let writer = File::open(&dir.0).unwrap();

        reader_a.try_lock_shared().unwrap();
        reader_b.try_lock_shared().unwrap();
        assert!(writer.try_lock().is_err());

        drop(reader_a);
        drop(reader_b);
        writer.try_lock().unwrap();
        let blocked_reader = File::open(&dir.0).unwrap();
        assert!(blocked_reader.try_lock_shared().is_err());
    }
}
