// SPDX-License-Identifier: MIT

mod fetch;
#[cfg(test)]
mod tests;

use super::{
    super::{Data, Draft, MAX_ENTRIES, draft},
    ActionError, FILE, LICENSE, MARKER, MAX_LICENSE, MAX_MARKER, MAX_PALETTE, backgrounds, palette,
};
use crate::appearance::hex;
use crowbar_theme::store::releases::Remote;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::Write as _,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const COMMIT: &str = "Accept: application/vnd.github.sha";
const TREE: &str = "Accept: application/vnd.github+json";
const RAW: &str = "Accept: */*";
const MAX_TREE: u64 = 256 * 1024;

fn unavailable() -> ActionError {
    ActionError::unavailable(
        "Cannot fetch the Omarchy theme. Check the public GitHub repository, revision and connection.",
    )
}

fn invalid() -> ActionError {
    ActionError::invalid_input("Choose a complete GitHub theme with regular data files, safe names and no links.")
}

fn project(url: &str) -> Result<(&str, &str), ActionError> {
    let bad = || ActionError::invalid_input("Use https://github.com/OWNER/REPO, optionally followed by /tree/REF.");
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

fn segment(name: &str) -> String {
    let mut value = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            value.push(char::from(b));
        } else {
            let _ = write!(value, "%{b:02X}");
        }
    }
    value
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
    fn size(&self, limit: u64) -> Result<u64, ActionError> {
        if self.kind != "blob" || !matches!(self.mode.as_str(), "100644" | "100755") {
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
            "Choose a GitHub theme with at most 64 entries per folder.",
        ));
    }
    let mut entries = BTreeMap::new();
    for entry in listing.tree {
        let name = &entry.path;
        if matches!(name.as_str(), "" | "." | "..")
            || name.len() > 255
            || name.contains(['/', '\\'])
            || name.contains(char::is_control)
            || !hex(&entry.sha, 40)
            || entries.insert(PathBuf::from(name), entry).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(entries)
}

/// Preview one public repository at a single revision, without publishing a draft.
pub fn import_omarchy(repository: &str, cancelled: &dyn Fn() -> bool) -> Result<Draft, ActionError> {
    let start = Instant::now();
    let check = || {
        if cancelled() {
            Err(ActionError::conflict("Import cancelled."))
        } else if start.elapsed() >= Duration::from_secs(120) {
            Err(ActionError::unavailable("The GitHub import timed out. Try again."))
        } else {
            Ok(())
        }
    };
    read(repository, &check, |url, accept, limit| {
        fetch::get(url, accept, limit, &check)
    })
}

fn read(
    repository: &str,
    check: &dyn Fn() -> Result<(), ActionError>,
    fetch: impl Fn(&str, &str, u64) -> Result<Vec<u8>, ActionError>,
) -> Result<Draft, ActionError> {
    let (project, revision) = project(repository)?;
    let (owner, slug) = project.split_once('/').ok_or_else(invalid)?;
    let get = |url: &str, accept, limit| {
        check()?;
        let bytes = fetch(url, accept, limit)?;
        check()?;
        if bytes.len() as u64 > limit {
            return Err(invalid());
        }
        Ok(bytes)
    };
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
    let raw = format!("https://raw.githubusercontent.com/{project}/{commit}");
    let file = |entry: &Entry, prefix: &str, limit| {
        let size = entry.size(limit)?;
        if size == 0 {
            return Ok(Vec::new());
        }
        let bytes = get(&format!("{raw}/{prefix}{}", segment(&entry.path)), RAW, size)?;
        if bytes.len() as u64 != size {
            return Err(invalid());
        }
        Ok(bytes)
    };
    let colors = root
        .get(Path::new(FILE))
        .ok_or_else(|| ActionError::invalid_input("This repository has no colors.toml."))?;
    let bytes = file(colors, "", MAX_PALETTE)?;
    let marker = root
        .get(Path::new(MARKER))
        .map(|entry| entry.size(MAX_MARKER))
        .transpose()?;
    let notice = root
        .get(Path::new(LICENSE))
        .map(|entry| file(entry, "", MAX_LICENSE))
        .transpose()?;
    let mut palette = palette(
        &bytes,
        Some(slug),
        Some(owner),
        marker.is_some(),
        notice.as_deref(),
        [FILE, MARKER, LICENSE]
            .into_iter()
            .filter(|name| root.get(Path::new(name)).is_some_and(|entry| entry.mode == "100755")),
    )?;
    let _ = write!(palette.source, " · GitHub {project} · {commit}");
    let folder = Path::new("backgrounds");
    let art = match root.get(folder) {
        None => BTreeMap::new(),
        Some(dir) if dir.mode == "040000" && dir.kind == "tree" => tree(&dir.sha)?,
        _ => return Err(invalid()),
    };
    backgrounds(&mut palette, folder, art.keys().cloned().collect(), |name, limit| {
        let entry = art.get(name).ok_or_else(invalid)?;
        let bytes = file(entry, "backgrounds/", limit)?;
        let error = |_| ActionError::io("Cannot keep a private copy of the wallpaper.");
        let mut handle = tempfile::tempfile().map_err(error)?;
        handle.write_all(&bytes).map_err(error)?;
        Ok(Data {
            file: handle,
            bytes,
            executable: entry.mode == "100755",
        })
    })?;
    check()?;
    draft(palette)
}
