// SPDX-License-Identifier: MIT
//! What an update of every package would change, asked of XBPS as the person.
//!
//! While XBPS itself has an update, the rest is asked for in a folder of its
//! own whose package database is the system's with the changed packages'
//! entries replaced. XBPS writes that database one key or value to a line, so
//! the entries are cut out as text and no XML is read here.

#[cfg(test)]
mod tests;

use super::{
    PACKAGE_DATABASE, PACKAGE_LISTS, UpdateRoot, XBPS_SETTINGS_FOLDERS, changed_packages, holds_updates_back,
    join_update_dry_runs, parse_package_lists, split_row_identifier, update_everything,
};
use crate::error::{ActionError, ErrorKind};
use crate::pending_package::PendingPackage;
use crate::snapshots::{self, RESTORE_WAITS};
use crate::software::xbps::{installed_versions, needs_index};
use crate::software::{DEFAULT_XBPS_QUERY, XBPS_INSTALL, has_xbps_stderr_error, validate_packages};
use crowbar_ipc::root_helper::refusal_of_an_install;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const PREVIEW_ROOT_PARENT: &str = "/var/tmp";
const PREVIEW_ROOT_PREFIX: &str = "crowbaros-software-";
const ABANDONED_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const NO_ANSWER: &str = "ERROR: failed to open repository";

/// Asks XBPS what updating every package would change. Nothing is changed,
/// and no root is needed.
pub fn pending_updates() -> Result<Vec<PendingPackage>, ActionError> {
    let rows = update_rows(Path::new(PACKAGE_DATABASE), Path::new(PREVIEW_ROOT_PARENT), output)?;
    pending_from(&rows, &installed_versions()?)
}

/// Asks XBPS what installing `packages` would change, themselves among it.
/// Nothing is changed, and no root is needed.
pub fn pending_install(packages: &[String]) -> Result<Vec<PendingPackage>, ActionError> {
    validate_packages(packages, "software install")?;
    pending_from(&install_rows(packages, needs_index()?)?, &installed_versions()?)
}

/// [`pending_install`] for an install that is to begin, which adds packages and
/// leaves those that are there as they are: one that would change any, or that
/// XBPS stops for what is installed, is refused as a conflict, before anybody is
/// asked. Void's list of packages is read anew. A repository that does not
/// answer is left out. The list on disk may supply a missing package or
/// dependency, but cannot overrule a fresh conflict. A pending restore takes
/// precedence because no update helps before the restart.
pub fn plan_install(root_helper_socket: &Path, packages: &[String]) -> Result<Vec<PendingPackage>, ActionError> {
    validate_packages(packages, "software install")?;
    let installed = std::cell::OnceCell::new();
    let version = |name: &str| {
        installed
            .get_or_init(|| installed_versions().unwrap_or_default())
            .get(name)
            .cloned()
    };
    let plan = |anew| {
        let rows = install_rows(packages, anew);
        let dry_run = rows.as_deref().map_err(|error| error.message.as_str());
        match refusal_of_an_install(dry_run, version) {
            Some(refusal) => Err(ActionError::conflict(refusal)),
            None => pending_from(&rows?, &HashMap::new()),
        }
    };
    plan(true)
        .or_else(|error| {
            if !error.message.contains(NO_ANSWER) {
                return Err(error);
            }
            if error.kind == ErrorKind::Conflict
                && error.message.contains("due to unresolved dependencies")
                && !error.message.contains("CONFLICT:")
                && !error.message.contains("breaks installed pkg")
                && !error.message.contains(" broken, needs '")
                && let Ok(rows) = plan(false)
                && supplies_missing(&error.message, &rows)
            {
                return Ok(rows);
            }
            if error.kind != ErrorKind::Unavailable {
                return Err(error);
            }
            match plan(false) {
                Err(cached) if cached.kind == ErrorKind::Conflict => Err(cached),
                Ok(rows) if only_missing_repository(&error.message) => Ok(rows),
                _ => Err(error),
            }
        })
        .map_err(|error| restart_comes_first(root_helper_socket, error))
}

fn supplies_missing(message: &str, rows: &[PendingPackage]) -> bool {
    let missing: Vec<_> = message
        .lines()
        .filter_map(|line| line.strip_prefix("MISSING: ").map(str::to_owned))
        .collect();
    !missing.is_empty()
        && install_rows(&missing, false)
            .and_then(|needed| pending_from(&needed, &HashMap::new()))
            .is_ok_and(|needed| !needed.is_empty() && needed.iter().all(|row| rows.contains(row)))
}

fn only_missing_repository(message: &str) -> bool {
    let errors = message.split_once("): ").map_or(message, |(_, errors)| errors);
    errors.lines().all(|line| {
        line.starts_with(NO_ANSWER)
            || (line.starts_with("ERROR: Package ") && line.ends_with(" not found in repository pool."))
            || !has_xbps_stderr_error(line)
    })
}

fn restart_comes_first(root_helper_socket: &Path, error: ActionError) -> ActionError {
    if snapshots::a_restore_waits_at(root_helper_socket) {
        return ActionError::conflict(RESTORE_WAITS);
    }
    error
}

fn install_rows(packages: &[String], anew: bool) -> Result<String, ActionError> {
    let how = if anew { &["-M", "-n", "--"][..] } else { &["-n", "--"] };
    let args = how.iter().copied().chain(packages.iter().map(String::as_str));
    let is_error = |line: &str| !line.starts_with(NO_ANSWER) && has_xbps_stderr_error(line);
    output_unless((XBPS_INSTALL, args.collect()), |said| said.lines().any(is_error))
}

fn xbps_install() -> Command {
    #[cfg(feature = "test-support")]
    if let Some(stand_in) = std::env::var_os("CROWBAR_TEST_XBPS_INSTALL") {
        return Command::new(stand_in);
    }
    Command::new(XBPS_INSTALL)
}

fn output(command: (&str, Vec<&str>)) -> Result<String, ActionError> {
    output_unless(command, has_xbps_stderr_error)
}

fn output_unless((program, args): (&str, Vec<&str>), has_failed: impl Fn(&str) -> bool) -> Result<String, ActionError> {
    let mut command = match program {
        XBPS_INSTALL => xbps_install(),
        _ => Command::new(DEFAULT_XBPS_QUERY),
    };
    let out = command
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| ActionError::unavailable(format!("{program}: {e}")))?;
    let said = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || has_failed(&said) {
        return Err(ActionError::unavailable(format!(
            "{program} ({}): {}",
            out.status,
            said.trim()
        )));
    }
    String::from_utf8(out.stdout).map_err(|_| ActionError::corrupt_state(format!("{program} returned invalid text.")))
}

pub(super) fn pending_from(
    rows: &str,
    installed: &HashMap<String, String>,
) -> Result<Vec<PendingPackage>, ActionError> {
    let unreadable = |row: &str| ActionError::corrupt_state(format!("Unexpected XBPS transaction row: {row}"));
    let mut pending = Vec::new();
    for row in rows
        .lines()
        .filter(|row| !row.trim().is_empty() && !row.starts_with("[*] Updating repository "))
    {
        let columns: Vec<_> = row.split_whitespace().collect();
        let [id, action, _arch, repository, size, archive] = columns.as_slice() else {
            return Err(unreadable(row));
        };
        let (name, version) = split_row_identifier(id)?;
        let number = |text: &str| text.parse::<u64>().map_err(|_| unreadable(row));
        let (size, archive) = (number(size)?, number(archive)?);
        let removed = match *action {
            "hold" | "configure" => continue,
            "remove" => true,
            "install" | "update" | "reinstall" | "downgrade" => false,
            _ => return Err(unreadable(row)),
        };
        let fetched = !removed && repository.contains("://");
        pending.push(PendingPackage {
            name: name.to_string(),
            action: action.to_string(),
            from: installed.get(name).cloned(),
            to: (!removed).then(|| version.to_string()),
            download: if fetched { archive } else { 0 },
            size: if removed { 0 } else { size },
        });
    }
    Ok(pending)
}

fn update_rows(
    database: &Path,
    root_parent: &Path,
    run: impl Fn((&str, Vec<&str>)) -> Result<String, ActionError>,
) -> Result<String, ActionError> {
    let first = run(update_everything())?;
    if !holds_updates_back(&first)? {
        return Ok(first);
    }
    let db =
        fs::read_to_string(database).map_err(|e| ActionError::io(format!("Reading {}: {e}", database.display())))?;
    let rest = updates_after(&first, &db, root_parent, run)?;
    Ok(join_update_dry_runs(&first, &rest))
}

fn updates_after(
    first: &str,
    db: &str,
    root_parent: &Path,
    run: impl Fn((&str, Vec<&str>)) -> Result<String, ActionError>,
) -> Result<String, ActionError> {
    let failed = |e| ActionError::io(format!("Preparing the look in {}: {e}", root_parent.display()));
    let folder = empty_root(root_parent).map_err(failed)?;
    let path = folder.path().to_string_lossy();
    let root = UpdateRoot(&path);
    run(root.fetch_indexes())?;
    let changes = changed_packages(first)
        .into_iter()
        .map(|(name, id)| {
            let package = id
                .map(|id| run(root.show(id)).map(|shown| changed_lines(id, &shown)))
                .transpose()?;
            Ok((name, package))
        })
        .collect::<Result<_, ActionError>>()?;
    fs::write(in_root(folder.path(), PACKAGE_DATABASE), database_after(db, changes)?).map_err(failed)?;
    run(root.updates())
}

fn changed_lines(id: &str, shown: &str) -> String {
    let escaped = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut lines = format!(
        "\t\t<key>pkgver</key>\n\t\t<string>{}</string>\n\t\t<key>state</key>\n\t\t<string>installed</string>\n",
        escaped(id)
    );
    for (list, items) in parse_package_lists(shown) {
        lines.push_str("\t\t<key>");
        lines.push_str(list);
        lines.push_str("</key>\n\t\t<array>\n");
        for item in items {
            lines.push_str("\t\t\t<string>");
            lines.push_str(&escaped(item));
            lines.push_str("</string>\n");
        }
        lines.push_str("\t\t</array>\n");
    }
    lines
}

fn key_of<'a>(line: &'a str, indent: &str) -> Option<&'a str> {
    line.strip_prefix(indent)?
        .strip_prefix("<key>")?
        .strip_suffix("</key>\n")
}

fn entry(name: &str, lines: &str) -> String {
    format!("\t<key>{name}</key>\n\t<dict>\n{lines}\t</dict>\n")
}

fn database_after(db: &str, mut changes: BTreeMap<&str, Option<String>>) -> Result<String, ActionError> {
    let unreadable = || ActionError::corrupt_state("XBPS's package database is not written as expected.");
    let mut after = String::with_capacity(db.len());
    let mut lines = db.split_inclusive('\n');
    let mut ended = false;
    while let Some(line) = lines.next() {
        if line == "</dict>\n" {
            for (name, change) in std::mem::take(&mut changes) {
                if let Some(changed) = change {
                    after.push_str(&entry(name, &changed));
                }
            }
            ended = true;
        }
        let Some((name, change)) = key_of(line, "\t").and_then(|name| changes.remove_entry(name)) else {
            after.push_str(line);
            continue;
        };
        if lines.next() != Some("\t<dict>\n") {
            return Err(unreadable());
        }
        let mut kept = String::new();
        let mut keeps = true;
        loop {
            let line = lines.next().ok_or_else(unreadable)?;
            if line == "\t</dict>\n" {
                break;
            }
            if let Some(key) = key_of(line, "\t\t") {
                keeps = !["pkgver", "state"].contains(&key) && !PACKAGE_LISTS.contains(&key);
            }
            if keeps {
                kept.push_str(line);
            }
        }
        if let Some(changed) = change {
            after.push_str(&entry(name, &(kept + &changed)));
        }
    }
    if ended { Ok(after) } else { Err(unreadable()) }
}

fn remove_abandoned_roots(parent: &Path) {
    let abandoned = |entry: &fs::DirEntry| {
        entry.file_name().to_string_lossy().starts_with(PREVIEW_ROOT_PREFIX)
            && entry
                .metadata()
                .and_then(|about| about.modified())
                .is_ok_and(|changed| changed.elapsed().is_ok_and(|age| age > ABANDONED_AFTER))
    };
    for entry in fs::read_dir(parent).into_iter().flatten().flatten().filter(abandoned) {
        let _ = fs::remove_dir_all(entry.path());
    }
}

fn in_root(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

fn empty_root(parent: &Path) -> io::Result<tempfile::TempDir> {
    remove_abandoned_roots(parent);
    let root = tempfile::Builder::new()
        .prefix(PREVIEW_ROOT_PREFIX)
        .tempdir_in(parent)?;
    for folder in XBPS_SETTINGS_FOLDERS {
        let link = in_root(root.path(), folder);
        link.parent().map_or(Ok(()), fs::create_dir_all)?;
        symlink(folder, link)?;
    }
    Ok(root)
}
