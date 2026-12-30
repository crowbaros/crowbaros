use super::{File, Path, ProjectError, Result, RuleWatch, failure, shown};
use rustix::fs::OFlags;
use std::ffi::OsStr;
use std::fs::{Metadata, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;

const MAX_SETTINGS: u64 = 8 * 1024 * 1024;
const MAX_FOLDERS: usize = 8;

pub(super) type Limits = fn(&Path, &str) -> Option<Vec<String>>;

pub(super) struct PathRules {
    names: Vec<String>,
    limits: Limits,
}

impl PathRules {
    pub(super) fn new(folder: &str, home: &Path, limits: Limits) -> Self {
        let mut names = vec![folder.to_owned()];
        for at in [Some(home.to_owned()), home.canonicalize().ok()].into_iter().flatten() {
            if let Ok(rest) = Path::new(folder).strip_prefix(at) {
                for home in [Path::new("~"), Path::new("$HOME"), Path::new("{env:HOME}"), home] {
                    names.extend(
                        home.join(rest)
                            .to_str()
                            .map(|name| name.trim_end_matches('/').to_owned()),
                    );
                }
            }
        }
        Self { names, limits }
    }

    pub(super) fn named(&self, rule: &str) -> Option<String> {
        let rule = rule.replace('\\', "");
        let found = self.names.iter().find_map(|name| part_naming(&rule, name))?;
        let end = found.find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ','));
        Some(found[..end.unwrap_or(found.len())].to_owned())
    }

    pub(super) fn reads(path: &Path) -> bool {
        let kind = path.extension().and_then(OsStr::to_str);
        matches!(kind, Some("json" | "jsonc" | "md"))
    }

    pub(super) fn check(&self, path: &Path, file: &File) -> Result<()> {
        self.check_text(path, text(file).as_deref())
    }

    pub(super) fn check_text(&self, path: &Path, text: Option<&str>) -> Result<()> {
        let rules = text.and_then(|text| (self.limits)(path, text));
        let rules = rules.ok_or_else(|| unreadable(path))?;
        rules.iter().find_map(|rule| self.named(rule)).map_or(Ok(()), |rule| {
            Err(failure(&format!(
                "{} has a rule for {}, which would not hold in a copy. Work in the folder, or ask the person.",
                shown(path).unwrap_or("A settings file"),
                shown(Path::new(&rule)).unwrap_or("this folder")
            )))
        })
    }

    pub(super) fn check_at(&self, path: &Path, watch: Option<&mut RuleWatch>) -> Result<()> {
        self.check_within(path, MAX_FOLDERS, watch)
    }

    fn check_within(&self, path: &Path, folders: usize, mut watch: Option<&mut RuleWatch>) -> Result<()> {
        if let Some(watch) = watch.as_deref_mut() {
            watch.target(path)?;
        }
        let failed = |_| unreadable(path);
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NONBLOCK.bits() as i32)
            .open(path);
        let file = match opened {
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(()),
            opened => opened.map_err(failed)?,
        };
        if !file.metadata().map_err(failed)?.is_dir() {
            return self.check(path, &file);
        }
        let folders = folders.checked_sub(1).ok_or_else(|| unreadable(path))?;
        for entry in path.read_dir().map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let path = entry.path();
            let reads = Self::reads(&path);
            if !reads
                && let Some(watch) = watch.as_deref_mut()
                && entry.file_type().map_err(failed)?.is_symlink()
            {
                watch.target(&path)?;
            }
            if reads || path.is_dir() {
                self.check_within(&path, folders, watch.as_deref_mut())?;
            }
        }
        Ok(())
    }
}

fn unreadable(path: &Path) -> ProjectError {
    failure(&format!(
        "Lever can’t read {}, so it can’t tell whether its rules would hold in a copy. Work in the folder, or ask the person.",
        shown(path).unwrap_or("a settings file")
    ))
}

pub(super) fn text(file: &File) -> Option<String> {
    let meta = file.metadata().ok().filter(Metadata::is_file)?;
    let mut text = String::new();
    let read = file.take(MAX_SETTINGS + 1).read_to_string(&mut text).ok()?;
    (meta.len() <= MAX_SETTINGS && read as u64 <= MAX_SETTINGS).then_some(text)
}

fn part_naming<'a>(rule: &'a str, folder: &str) -> Option<&'a str> {
    let in_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '@' | '~');
    rule.match_indices(folder).find_map(|(at, _)| {
        let other = rule[..at].ends_with(in_name)
            || rule[at + folder.len()..].starts_with(|c| in_name(c) || matches!(c, '?' | '['));
        (!other).then(|| &rule[at..])
    })
}
