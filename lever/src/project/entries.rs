use super::ProjectError;
use crowbar_protocol::lever::CopyExclusion;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use rustix::fs::{AtFlags, FileType, Mode, OFlags, Stat, openat, statat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

type Result<T> = std::result::Result<T, ProjectError>;

fn failure(message: &str) -> ProjectError {
    ProjectError::Filesystem(message.into())
}

pub(super) const IGNORE_BYTES: u64 = 64 * 1024;
pub(super) const READ_FILE: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

fn character_class(chars: &mut std::str::Chars<'_>) -> Option<()> {
    if chars.as_str().starts_with(['!', '^']) {
        chars.next();
    }
    let mut first = true;
    while let Some(member) = chars.next() {
        match member {
            ']' if !first => return Some(()),
            '-' if !first && !chars.as_str().starts_with(']') => return None,
            '\\' => return None,
            '[' if chars.as_str().starts_with(':') => {
                let (name, tail) = chars.as_str()[1..].split_once(":]")?;
                if !matches!(
                    name,
                    "alnum"
                        | "alpha"
                        | "blank"
                        | "cntrl"
                        | "digit"
                        | "graph"
                        | "lower"
                        | "print"
                        | "punct"
                        | "space"
                        | "upper"
                        | "xdigit"
                ) {
                    return None;
                }
                *chars = tail.chars();
            }
            _ if !member.is_ascii() => return None,
            _ if chars.as_str().starts_with('-') && !chars.as_str().starts_with("-]") => {
                chars.next();
                let end = chars.next()?;
                if !end.is_ascii() || end < member || matches!(end, '\\' | '[' | '-') {
                    return None;
                }
            }
            _ => {}
        }
        first = false;
    }
    None
}

fn git_pattern(line: &str) -> Option<std::borrow::Cow<'_, str>> {
    if line.starts_with('#') || !line.contains(['[', '{', '}']) {
        return Some(line.into());
    }
    let mut pattern = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                pattern.push(c);
                pattern.extend(chars.next());
            }
            '[' => {
                pattern.push(c);
                let rest = chars.as_str();
                character_class(&mut chars)?;
                pattern.push_str(&rest[..rest.len() - chars.as_str().len()]);
            }
            '{' | '}' => {
                pattern.push('\\');
                pattern.push(c);
            }
            _ => pattern.push(c),
        }
    }
    Some(pattern.into())
}

#[derive(Clone, Default)]
pub(super) struct Ignores {
    pub(super) stack: Vec<Arc<Gitignore>>,
    bytes: usize,
}

impl Ignores {
    pub(super) fn add(&mut self, root: &Path, rules: &str) -> Result<()> {
        let mut builder = GitignoreBuilder::new(root);
        builder.allow_unclosed_class(false);
        let bad = || failure("Could not check this folder's ignore rules. Review them before copying.");
        self.bytes += rules.len();
        if rules.len() > IGNORE_BYTES as usize || self.bytes > 1024 * 1024 || rules.lines().count() > 2048 {
            return Err(bad());
        }
        for line in rules.strip_prefix('\u{feff}').unwrap_or(rules).lines() {
            if line.len() > 4096 {
                return Err(bad());
            }
            builder
                .add_line(None, &git_pattern(line).ok_or_else(bad)?)
                .map_err(|_| bad())?;
        }
        self.stack.push(Arc::new(builder.build().map_err(|_| bad())?));
        Ok(())
    }

    pub(super) fn read(&mut self, dir: &File, root: &Path) -> Result<()> {
        let stat = match statat(dir, ".gitignore", AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let kind = FileType::from_raw_mode(stat.st_mode);
        if kind == FileType::Directory {
            return Ok(());
        }
        if kind == FileType::RegularFile && stat.st_nlink == 0 {
            return Err(changed());
        }
        if kind != FileType::RegularFile || stat.st_nlink != 1 || stat.st_dev != dir.metadata()?.dev() {
            return Err(failure(
                "Lever needs a local, regular .gitignore file without links. Check the file or exclude the folder.",
            ));
        }
        let (file, meta) = open_entry(dir, OsStr::new(".gitignore"), READ_FILE, &stat)?;
        self.read_file(&file, &meta, root)?;
        Ok(())
    }

    pub(super) fn read_file(&mut self, file: &File, meta: &Metadata, root: &Path) -> Result<String> {
        if meta.len() > IGNORE_BYTES {
            return Err(failure("Each .gitignore must fit in 64 KiB. Review it before copying."));
        }
        let mut text = String::new();
        let size = file.take(IGNORE_BYTES + 1).read_to_string(&mut text)?;
        unchanged(file, meta)?;
        if size as u64 != meta.len() {
            return Err(changed());
        }
        self.add(root, &text)?;
        Ok(text)
    }

    pub(super) fn matched(&self, relative: &Path, is_dir: bool) -> bool {
        self.stack
            .iter()
            .rev()
            .map(|rules| rules.matched(relative, is_dir))
            .find(|m| !m.is_none())
            .is_some_and(|m| m.is_ignore())
    }
}

pub(super) fn changed() -> ProjectError {
    ProjectError::SourceChanged("The source changed while Lever was copying it. Check the files and try again.".into())
}

pub(super) fn vanished(error: Errno) -> ProjectError {
    match error {
        Errno::NOENT | Errno::LOOP | Errno::NOTDIR => changed(),
        _ => error.into(),
    }
}

pub(super) fn open_entry(dir: &File, name: &OsStr, flags: OFlags, stat: &Stat) -> Result<(File, Metadata)> {
    let entry = File::from(openat(dir, name, flags, Mode::empty()).map_err(vanished)?);
    let meta = entry.metadata()?;
    if meta.dev() != stat.st_dev
        || meta.ino() != stat.st_ino
        || meta.mode() != stat.st_mode
        || meta.ctime() != stat.st_ctime
        || meta.ctime_nsec() != stat.st_ctime_nsec as i64
    {
        return Err(changed());
    }
    Ok((entry, meta))
}

pub(super) fn unchanged(file: &File, before: &Metadata) -> Result<()> {
    let after = file.metadata()?;
    if after.ctime() != before.ctime() || after.ctime_nsec() != before.ctime_nsec() || after.len() != before.len() {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn git_metadata(dir: &File) -> Result<bool> {
    git_metadata_after(Some(dir), |_, _| false)
}

pub(super) fn git_metadata_after(dir: Option<&File>, added: impl Fn(&str, FileType) -> bool) -> Result<bool> {
    for (name, expected) in [
        ("HEAD", FileType::RegularFile),
        ("objects", FileType::Directory),
        ("refs", FileType::Directory),
    ] {
        if added(name, expected) {
            continue;
        }
        let Some(dir) = dir else { return Ok(false) };
        match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == expected => {}
            Ok(_) | Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

pub(super) fn excluded_name(path: &Path) -> Option<CopyExclusion> {
    let name = path.file_name()?.as_encoded_bytes().to_ascii_lowercase();
    let name = name.as_slice();
    if name == b".git" {
        Some(CopyExclusion::GitMetadata)
    } else if matches!(
        name,
        b".env"
            | b".envrc"
            | b".ssh"
            | b".aws"
            | b".gnupg"
            | b".netrc"
            | b".npmrc"
            | b".pypirc"
            | b".git-credentials"
            | b"id_rsa"
            | b"id_ed25519"
            | b"id_dsa"
            | b"id_ecdsa"
            | b"credentials"
            | b"credentials.json"
            | b"credentials.toml"
            | b".secret"
            | b"secrets"
            | b".secrets"
            | b"secrets.json"
            | b"secrets.toml"
            | b"secrets.yaml"
            | b"secrets.yml"
            | b".kube"
            | b".docker"
    ) || name.starts_with(b".env.")
        || name.ends_with(b".pem")
        || name.ends_with(b".key")
        || name.ends_with(b".p12")
        || name.ends_with(b".pfx")
        || name.ends_with(b".kdbx")
    {
        Some(CopyExclusion::Sensitive)
    } else if matches!(
        name,
        b"target"
            | b"node_modules"
            | b"dist"
            | b"build"
            | b".cache"
            | b"__pycache__"
            | b".venv"
            | b".tox"
            | b".pytest_cache"
            | b".next"
            | b".gradle"
            | b".terraform"
            | b".lab"
    ) || name.ends_with(b".pyc")
    {
        Some(CopyExclusion::Generated)
    } else {
        None
    }
}

pub(super) fn group_id(meta: &Metadata) -> u32 {
    let id = meta.gid();
    #[cfg(test)]
    let id = group_fixture::reported(meta, id);
    id
}

#[cfg(test)]
pub(super) mod group_fixture {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static CHANGED: RefCell<Option<File>> = const { RefCell::new(None) };
    }

    pub(in crate::project) fn change(path: &Path) {
        CHANGED.replace(Some(File::open(path).unwrap()));
    }

    pub(super) fn reported(meta: &Metadata, id: u32) -> u32 {
        let changed = CHANGED.with_borrow(|file| {
            file.as_ref().is_some_and(|file| {
                let saved = file.metadata().unwrap();
                (saved.dev(), saved.ino()) == (meta.dev(), meta.ino())
            })
        });
        id ^ u32::from(changed)
    }
}
