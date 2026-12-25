// SPDX-License-Identifier: MIT

mod fetch;
mod pictures;
#[cfg(test)]
mod tests;

use super::{
    super::{
        Imported, LIGHT_PICTURES, Skips, Watch, imported,
        marketplace::{Entry as Listed, Marketplace},
        segment,
    },
    ActionError, FILE, LICENSES, MARKER, MAX_LICENSE, MAX_MARKER, MAX_PALETTE, Notice, Origin, is_license, loose_table,
    loose_text, palette,
};
use crate::{ErrorKind, appearance::hex};
use crowbar_theme::store::releases::Remote;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

const COMMIT: &str = "Accept: application/vnd.github.sha";
const TREE: &str = "Accept: application/vnd.github+json";
const RAW: &str = "Accept: */*";
const MAX_TREE: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 512;

fn unavailable() -> ActionError {
    ActionError::unavailable("GitHub cannot be reached. Check your connection, then try again.")
}

const MISSING: &str = "GitHub does not have this theme. Check the address, that the repository is public and that the branch, tag or commit exists.";

const MOVED: &str = "This repository has moved. Open its address in a browser, then import the address it leads to.";

fn invalid() -> ActionError {
    ActionError::invalid_input(
        "CrowbarOS cannot read this theme. Its files on GitHub are incomplete, are links or have unsafe names.",
    )
}

fn project(url: &str) -> Result<(&str, &str), ActionError> {
    let bad = || {
        ActionError::invalid_input(
            "This GitHub link is not a repository. Use the address of the repository, or of one of its branches, tags or commits.",
        )
    };
    let url = url.strip_suffix('/').unwrap_or(url);
    let (base, revision) = match url
        .strip_prefix("https://github.com/")
        .ok_or_else(bad)?
        .splitn(3, '/')
        .nth(2)
    {
        None => (url, "HEAD"),
        Some(suffix) => (
            url.strip_suffix(suffix)
                .and_then(|s| s.strip_suffix('/'))
                .ok_or_else(bad)?,
            suffix.strip_prefix("tree/").ok_or_else(bad)?,
        ),
    };
    let path = Remote::github_project(base.strip_suffix(".git").unwrap_or(base)).ok_or_else(bad)?;
    if revision.len() > 128
        || revision.contains("..")
        || revision
            .split('/')
            .any(|s| s.is_empty() || s.starts_with(['.', '-']) || s.ends_with('.') || s.ends_with(".lock"))
        || !revision
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c))
    {
        return Err(bad());
    }
    Ok((path, revision))
}

#[derive(Deserialize)]
struct Entry {
    path: String,
    mode: String,
    #[serde(rename = "type")]
    kind: String,
    sha: String,
    size: Option<u64>,
}

impl Entry {
    fn is_link(&self) -> bool {
        self.mode == "120000"
    }

    fn is_file(&self) -> bool {
        self.kind == "blob" && matches!(self.mode.as_str(), "100644" | "100755")
    }

    fn size(&self, limit: u64) -> Result<u64, ActionError> {
        if !self.is_file() {
            return Err(invalid());
        }
        self.size
            .filter(|&n| n <= limit)
            .ok_or_else(|| ActionError::invalid_input("A GitHub theme file is too large or has no size."))
    }
}

#[derive(Deserialize)]
struct Tree {
    truncated: bool,
    tree: Vec<Entry>,
}

fn entries(bytes: &[u8]) -> Result<BTreeMap<PathBuf, Entry>, ActionError> {
    let listing: Tree = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if listing.truncated || listing.tree.len() > MAX_ENTRIES {
        return Err(ActionError::invalid_input(
            "Choose a GitHub theme with at most 512 entries per folder.",
        ));
    }
    let mut entries = BTreeMap::new();
    for entry in listing.tree {
        let name = &entry.path;
        if matches!(name.as_str(), "" | "." | "..")
            || name.len() > 255
            || name.contains('/')
            || !hex(&entry.sha, 40)
            || entries.insert(PathBuf::from(name), entry).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(entries)
}

fn raw(project: &str, commit: &str) -> String {
    format!("https://raw.githubusercontent.com/{project}/{commit}")
}

/// The requests of one import, all of them checked for its end and followed.
struct Line<'a> {
    watch: Watch<'a>,
    fetch: &'a Fetch<'a>,
}

type Fetch<'a> = dyn Fn(&str, &str, u64, &dyn Fn(u64)) -> Result<Vec<u8>, ActionError> + 'a;

impl Line<'_> {
    fn get(&self, url: &str, accept: &str, limit: u64, seen: &dyn Fn(u64)) -> Result<Vec<u8>, ActionError> {
        self.watch.check()?;
        let bytes = (self.fetch)(url, accept, limit, seen)?;
        self.watch.check()?;
        if bytes.len() as u64 > limit {
            return Err(invalid());
        }
        Ok(bytes)
    }

    fn whole(&self, url: &str, accept: &str, size: u64, seen: &dyn Fn(u64)) -> Result<Vec<u8>, ActionError> {
        let other = || ActionError::unavailable("GitHub sent something other than the file it lists. Try again later.");
        match self.get(url, accept, size, seen) {
            Ok(bytes) if bytes.len() as u64 == size => Ok(bytes),
            Err(error) if error.kind != ErrorKind::InvalidInput => Err(error),
            _ => Err(other()),
        }
    }
}

/// Read one public repository at a single revision, without saving anything.
pub(in super::super) fn import(
    market: &Marketplace,
    repository: &str,
    listed: Option<&Listed>,
    all: bool,
    watch: Watch<'_>,
) -> Result<Imported, ActionError> {
    let (missing, moved) = match listed {
        None => (MISSING.to_owned(), MOVED.to_owned()),
        Some(entry) => (
            format!("“{}” is no longer on GitHub, where its author kept it.", entry.name),
            format!(
                "“{}” has moved on GitHub and the marketplace has its old address. Open github.com/{} in a browser, then import the address it leads to.",
                entry.name, entry.project
            ),
        ),
    };
    let lost = fetch::Lost {
        missing: &missing,
        moved: &moved,
    };
    let line = Line {
        watch,
        fetch: &|url, accept, limit, seen| fetch::get(market, url, accept, limit, &lost, &watch, seen),
    };
    read(repository, listed, all, &line)
}

/// Read a marketplace theme at the commit that the marketplace checked.
pub(in super::super) fn import_entry(
    market: &Marketplace,
    entry: &Listed,
    all: bool,
    watch: Watch<'_>,
) -> Result<Imported, ActionError> {
    let repository = format!("https://github.com/{}/tree/{}", entry.project, entry.commit);
    import(market, &repository, Some(entry), all, watch)
}

fn read(repository: &str, listed: Option<&Listed>, all: bool, line: &Line<'_>) -> Result<Imported, ActionError> {
    let (project, revision) = project(repository)?;
    let (_, slug) = project.split_once('/').ok_or_else(invalid)?;
    let get = |url: &str, accept, limit| line.get(url, accept, limit, &|_| ());
    let api = format!("https://api.github.com/repos/{project}");
    let commit = get(&format!("{api}/commits/{}", segment(revision)), COMMIT, 41)?;
    let commit = std::str::from_utf8(&commit)
        .map_err(|_| invalid())?
        .trim_end_matches('\n');
    let pinned = revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex(commit, 40) || pinned && !revision.eq_ignore_ascii_case(commit) {
        return Err(invalid());
    }
    let tree = |id: &str| entries(&get(&format!("{api}/git/trees/{id}"), TREE, MAX_TREE)?);
    let root = tree(commit)?;
    let raw = raw(project, commit);
    let file = |entry: &Entry, limit| match entry.size(limit)? {
        0 => Ok(Vec::new()),
        size => line.whole(&format!("{raw}/{}", segment(&entry.path)), RAW, size, &|_| ()),
    };
    let mut unread = Vec::new();
    let colors = match root.get(Path::new(FILE)) {
        None => Err(ActionError::invalid_input("This repository has no colors.toml.")),
        Some(entry) => match entry.size(MAX_PALETTE) {
            Ok(_) => Ok(file(entry, MAX_PALETTE)?),
            Err(error) => Err(error),
        },
    };
    let marker = root.get(Path::new(MARKER)).map(|entry| entry.size(MAX_MARKER).is_ok());
    if marker == Some(false) {
        unread.push(format!("{MARKER}, which cannot be read"));
    }
    let kind = |name: &str| {
        let name = name.to_ascii_lowercase();
        LICENSES.iter().position(|kind| name.starts_with(kind))
    };
    let licenses = root
        .values()
        .filter(|entry| entry.kind == "blob" && is_license(&entry.path));
    let license = licenses.min_by_key(|entry| kind(&entry.path));
    let notice = license
        .map(|entry| {
            let readable = entry.size(MAX_LICENSE).is_ok();
            let text = readable.then(|| file(entry, MAX_LICENSE)).transpose()?;
            Ok::<_, ActionError>(Notice {
                file: entry.path.clone(),
                text: text.as_deref().map(loose_text),
            })
        })
        .transpose()?;
    let executable = [FILE, MARKER]
        .into_iter()
        .chain(license.map(|entry| entry.path.as_str()));
    let executable = executable.filter(|name| root.get(Path::new(name)).is_some_and(|entry| entry.mode == "100755"));
    let origin = Origin {
        project,
        commit,
        listed,
        own: colors.as_deref().map_or_default(loose_table),
        notice,
    };
    let convert = |bytes: &[u8]| {
        palette(
            bytes,
            Some(slug),
            Some(&origin),
            marker == Some(true),
            None,
            executable.clone(),
        )
    };
    let own = colors.and_then(|bytes| convert(&bytes));
    let mut palette = match (own, listed.and_then(Listed::palette)) {
        (Err(_), Some(known)) => {
            let mut palette = convert(known.as_bytes())?;
            palette.inferred.push("Colors read by the marketplace".into());
            palette
        }
        (own, _) => own?,
    };
    let _ = write!(palette.source, " · GitHub {project} · {commit}");
    let art = match root.get(Path::new("backgrounds")) {
        None => Ok(BTreeMap::new()),
        Some(dir) if dir.mode == "040000" && dir.kind == "tree" => tree(&dir.sha),
        Some(_) => Err(invalid()),
    };
    let art = match art {
        Err(error) if error.kind == ErrorKind::InvalidInput => {
            unread.push("The backgrounds folder, which cannot be read".into());
            BTreeMap::new()
        }
        art => art?,
    };
    palette.skipped.append(&mut unread);
    let mut skips = Skips::default();
    let listed = pictures::choose(project, commit, &art, &mut skips);
    let left = listed.left();
    let light = all || left.bytes <= LIGHT_PICTURES;
    if left.count == 0 {
        palette.skipped.push("No backgrounds found".into());
    } else if light {
        palette.pictures = pictures::read(&listed, line, &mut skips)?;
    }
    skips.report(&mut palette.skipped);
    line.watch.check()?;
    let mut imported = imported(palette)?;
    imported.videos = skips.videos;
    if !light {
        imported.report.wallpapers_left = Some(left);
        imported.theme.left = Some(Arc::new(listed));
    }
    Ok(imported)
}
