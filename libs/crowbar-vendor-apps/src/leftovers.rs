//! What an app leaves of its own once it is removed: the processes still
//! running from its folder or from what it keeps, and how large what it
//! keeps is. Nothing here stops or deletes anything.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crowbar_actions::vendor_apps::VendorAppProcess;

const PROC: &str = "/proc";

/// What the kernel adds to the program's path of a process whose program
/// file has since been deleted.
const DELETED: &[u8] = b" (deleted)";

/// Each process this person can see whose program is in one of `folders`,
/// this one aside, in the order of their ids.
pub(crate) fn running_from(folders: &[PathBuf]) -> Vec<VendorAppProcess> {
    processes_in(Path::new(PROC), std::process::id(), |_, program| {
        is_in(program, folders)
    })
}

pub(crate) fn using(folders: &[PathBuf]) -> Vec<VendorAppProcess> {
    using_in(Path::new(PROC), std::process::id(), folders)
}

fn using_in(proc: &Path, own: u32, folders: &[PathBuf]) -> Vec<VendorAppProcess> {
    processes_in(proc, own, |process, program| {
        is_in(program, folders)
            || std::fs::read_dir(process.join("fd"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|open| std::fs::read_link(open.path()).ok())
                .any(|file| is_in(&without_deleted(&file), folders))
    })
}

fn is_in(path: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().any(|folder| path.starts_with(folder))
}

fn processes_in(proc: &Path, own: u32, wanted: impl Fn(&Path, &Path) -> bool) -> Vec<VendorAppProcess> {
    let mut found: Vec<VendorAppProcess> = std::fs::read_dir(proc)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            if pid == own {
                return None;
            }
            let program = without_deleted(&std::fs::read_link(entry.path().join("exe")).ok()?);
            if !wanted(&entry.path(), &program) {
                return None;
            }
            let command = std::fs::read(entry.path().join("cmdline"))
                .ok()
                .map(|line| command_line(&line))
                .filter(|line| !line.is_empty())
                .unwrap_or_else(|| printable(&program.display().to_string()));
            Some(VendorAppProcess { pid, command })
        })
        .collect();
    found.sort_by_key(|process| process.pid);
    found
}

fn without_deleted(exe: &Path) -> PathBuf {
    let bytes = exe.as_os_str().as_bytes();
    let kept = bytes.strip_suffix(DELETED).unwrap_or(bytes);
    PathBuf::from(OsStr::from_bytes(kept))
}

fn command_line(raw: &[u8]) -> String {
    raw.split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| printable(&String::from_utf8_lossy(arg)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `path` with every link on the way resolved, as the kernel names a
/// process's program: as much of it as is there, and the rest as given.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|there| {
            let real = std::fs::canonicalize(there).ok()?;
            Some(real.join(path.strip_prefix(there).ok()?))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

/// `path` with every link above it resolved, and none in its own place.
pub(crate) fn resolved_above(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(above), Some(name)) => resolved(above).join(name),
        _ => path.to_path_buf(),
    }
}

/// Text as it may be shown at a terminal: each control character is `?`.
pub(crate) fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// What the files under `path` hold, in bytes, no link followed. `None`
/// when nothing is there.
pub(crate) fn size(path: &Path) -> Option<u64> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_dir() {
        return Some(meta.len());
    }
    let mut total = 0;
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                folders.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    Some(total)
}

/// A word of a command line a person can paste into a shell as it is.
/// A path from the home is shown after `~/`, outside the quotes, so the
/// shell still reads the `~`.
pub(crate) fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+=:,@%".contains(&b));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    fn process(proc: &Path, pid: u32, exe: &str, cmdline: &[u8]) {
        let dir = proc.join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        symlink(exe, dir.join("exe")).unwrap();
        std::fs::write(dir.join("cmdline"), cmdline).unwrap();
    }

    #[test]
    fn a_process_whose_program_is_in_a_folder_is_found_even_once_the_program_is_deleted() {
        let proc = TempDir::new().unwrap();
        let p = proc.path();
        process(
            p,
            40,
            "/home/alex/.codex/packages/bin/codex",
            b"/home/alex/.codex/packages/bin/codex\0app-server\0--managed-daemon\0",
        );
        process(
            p,
            7,
            "/home/alex/.local/share/crowbaros/apps/codex/bin/codex (deleted)",
            b"codex\0",
        );
        process(p, 9, "/usr/bin/bash", b"bash\0");
        process(p, 99, "/home/alex/.codex/bin/codex", b"this one\0");
        process(p, 8, "/home/alex/.codex/bin/codex", b"codex\0\x1b[2Jhidden\0");
        process(p, 11, "/home/alex/.codexes/bin/other", b"other\0");
        process(p, 12, "/home/alex/.codex/bin/codex", b"");
        std::fs::create_dir_all(p.join("self")).unwrap();
        let folders = [
            PathBuf::from("/home/alex/.local/share/crowbaros/apps/codex"),
            PathBuf::from("/home/alex/.codex"),
        ];
        assert_eq!(
            processes_in(p, 99, |_, program| is_in(program, &folders)),
            [
                VendorAppProcess {
                    pid: 7,
                    command: "codex".into()
                },
                VendorAppProcess {
                    pid: 8,
                    command: "codex ?[2Jhidden".into()
                },
                VendorAppProcess {
                    pid: 12,
                    command: "/home/alex/.codex/bin/codex".into()
                },
                VendorAppProcess {
                    pid: 40,
                    command: "/home/alex/.codex/packages/bin/codex app-server --managed-daemon".into()
                },
            ]
        );
    }

    #[test]
    fn a_size_counts_every_file_under_a_folder_and_follows_no_link() {
        let home = TempDir::new().unwrap();
        let kept = home.path().join(".codex");
        std::fs::create_dir_all(kept.join("packages/bin")).unwrap();
        std::fs::write(kept.join("auth.json"), [0u8; 100]).unwrap();
        std::fs::write(kept.join("packages/bin/codex"), [0u8; 2000]).unwrap();
        let elsewhere = home.path().join("big");
        std::fs::write(&elsewhere, [0u8; 50_000]).unwrap();
        symlink(&elsewhere, kept.join("link")).unwrap();
        let link_len = std::fs::symlink_metadata(kept.join("link")).unwrap().len();
        assert_eq!(size(&kept), Some(2100 + link_len));
        assert_eq!(size(&kept.join("auth.json")), Some(100));
        assert_eq!(size(&home.path().join(".nothing")), None);
    }

    #[test]
    fn a_word_is_quoted_only_where_a_shell_would_read_it_otherwise() {
        assert_eq!(quoted(".codex"), ".codex");
        assert_eq!(quoted(".config/T3 Code"), "'.config/T3 Code'");
        assert_eq!(quoted("~"), "'~'");
        assert_eq!(quoted("it's"), r"'it'\''s'");
    }
}
