use super::{
    DEFAULT_XBPS_QUERY, ENV_XBPS_QUERY, InventoryPackage, InventoryQuery, MAX_QUERY_CHARS, MAX_SEARCH_LIMIT,
    SoftwarePackage, SoftwareResult, SoftwareSearchHit, SoftwareSearchResult, XBPS_QUERY_NAME,
    is_valid_xbps_package_selector, parse_inventory, split_inventory_row, validate_packages,
};
use crate::error::ActionError;
use crate::root_helper;
use crate::vendor_apps::VendorAppsPort;
use crate::vendor_apps::catalog::void_apps::{self, VoidApps};
use crowbar_ipc::package_use::{PackageFiles, read_packages};
use crowbar_ipc::root_helper::{OutputStream, RootAct, is_valid_xbps_package_name};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Path to the `xbps-query` binary (`CROWBAR_XBPS_QUERY` when set and
/// non-empty, otherwise [`DEFAULT_XBPS_QUERY`]).
pub fn xbps_query_path() -> PathBuf {
    match std::env::var_os(ENV_XBPS_QUERY) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(DEFAULT_XBPS_QUERY),
    }
}

/// The name and the version of a `<name>-<version>` package identifier,
/// split at its last hyphen, when `is_name` takes the name and the version
/// is not empty.
pub fn split_package_identifier(id: &str, is_name: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    id.rsplit_once('-')
        .filter(|(name, version)| is_name(name) && !version.is_empty())
}

pub(super) fn split_pkgver(id: &str) -> Result<(&str, &str), ActionError> {
    split_package_identifier(id, is_valid_xbps_package_name)
        .ok_or_else(|| ActionError::corrupt_state(format!("Invalid XBPS package identifier: '{id}'.")))
}

/// Reports whether `stderr` from an XBPS command carries an error diagnostic.
pub fn has_xbps_stderr_error(stderr: &str) -> bool {
    let is_there = |line: &str| line.starts_with("ERROR: Package ") && line.ends_with(" already installed.");
    stderr
        .lines()
        .any(|line| line.starts_with("ERROR:") && !is_there(line) || line.contains("failed to fetch"))
}

fn xbps_unavailable_error(xbps_query: &Path, out: &Output, err: &str) -> ActionError {
    let detail = if err.trim().is_empty() {
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else {
        err.trim().to_string()
    };
    let name = xbps_query
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(XBPS_QUERY_NAME);
    if detail.is_empty() {
        ActionError::unavailable(format!("{name} failed ({}).", out.status))
    } else {
        ActionError::unavailable(format!("{name} ({}): {detail}", out.status))
    }
}

fn run_xbps_raw(xbps_query: &Path, args: &[&str]) -> Result<Output, ActionError> {
    Command::new(xbps_query)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                ActionError::unavailable(format!(
                    "XBPS query command '{}' is unavailable: {e}",
                    xbps_query.display()
                ))
            } else {
                ActionError::io(format!("Failed to run {}: {e}", xbps_query.display()))
            }
        })
}

fn decode_xbps_stdout(xbps_query: &Path, stdout: Vec<u8>) -> Result<String, ActionError> {
    String::from_utf8(stdout)
        .map_err(|_| ActionError::corrupt_state(format!("{} returned invalid UTF-8.", xbps_query.display())))
}

fn run_xbps_ok(xbps_query: &Path, args: &[&str]) -> Result<String, ActionError> {
    let out = run_xbps_raw(xbps_query, args)?;
    let err = String::from_utf8_lossy(&out.stderr);
    // Some XBPS queries exit 0 even when a repository mirror failed to fetch.
    if !out.status.success() || has_xbps_stderr_error(&err) {
        return Err(xbps_unavailable_error(xbps_query, &out, &err));
    }
    decode_xbps_stdout(xbps_query, out.stdout)
}

fn missing(out: &Output) -> bool {
    out.status.code() == Some(2) && String::from_utf8_lossy(&out.stderr).trim().is_empty()
}

pub(super) fn run_xbps_optional(xbps_query: &Path, args: &[&str]) -> Result<Option<String>, ActionError> {
    let out = run_xbps_raw(xbps_query, args)?;
    if missing(&out) {
        return Ok(None);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || has_xbps_stderr_error(&err) {
        return Err(xbps_unavailable_error(xbps_query, &out, &err));
    }
    decode_xbps_stdout(xbps_query, out.stdout).map(Some)
}

fn unopened(line: &str) -> bool {
    line.starts_with("ERROR: failed to open repository:")
}

fn repository_answer(xbps_query: &Path, out: Output) -> Result<(String, bool), ActionError> {
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(xbps_unavailable_error(xbps_query, &out, &err));
    }
    let mut incomplete = false;
    for line in err.lines() {
        if unopened(line) {
            incomplete = true;
        } else if has_xbps_stderr_error(line) {
            return Err(xbps_unavailable_error(xbps_query, &out, &err));
        }
    }
    Ok((decode_xbps_stdout(xbps_query, out.stdout)?, incomplete))
}

/// Parses `xbps-query -L` output to decide whether any configured repository
/// lacks a cached local index (`-1`), requiring `-M` in-memory sync.
pub fn parse_repos_need_index(text: &str) -> Result<bool, ActionError> {
    let mut any = false;
    for line in text.lines() {
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        any = true;
        if first == "-1" {
            return Ok(true);
        }
    }
    if !any {
        return Err(ActionError::unavailable("No XBPS repositories are configured."));
    }
    Ok(false)
}

/// Reports whether any configured Void repository lacks a cached index on disk.
pub fn needs_index() -> Result<bool, ActionError> {
    needs_index_with(&xbps_query_path())
}

/// Same as [`needs_index`] targeting an explicit `xbps-query` binary path.
pub fn needs_index_with(xbps_query: &Path) -> Result<bool, ActionError> {
    repository_indexes(xbps_query).map(|(fetch, _)| fetch)
}

fn repository_indexes(xbps_query: &Path) -> Result<(bool, bool), ActionError> {
    let text = run_xbps_ok(xbps_query, &["-L"])?;
    let missing_local = text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("-1") && fields.next().is_some_and(|path| path.starts_with('/'))
    });
    Ok((parse_repos_need_index(&text)?, missing_local))
}

/// Parses `xbps-query -l` output into a map from package name to installed
/// version for fully installed (`ii`) packages.
pub fn parse_installed(text: &str) -> Result<HashMap<String, String>, ActionError> {
    let mut installed = HashMap::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (status, id, _) = split_inventory_row(line)
            .ok_or_else(|| ActionError::corrupt_state(format!("Incomplete XBPS inventory row: '{line}'.")))?;
        if !matches!(status, "ii" | "uu" | "hr" | "??") {
            return Err(ActionError::corrupt_state(format!(
                "Unexpected XBPS package state '{status}'."
            )));
        }
        let (name, version) = split_pkgver(id)?;
        if status == "ii" {
            installed.insert(name.to_owned(), version.to_owned());
        }
    }
    Ok(installed)
}

/// The version of each fully installed package, by name, from
/// `xbps-query -l`.
pub fn installed_versions() -> Result<HashMap<String, String>, ActionError> {
    let query = InventoryQuery::Installed;
    parse_installed(&answer_of(query.command(), &query.to_string())?)
}

/// The installed packages, each with whether it was installed by hand.
pub fn inventory() -> Result<Vec<InventoryPackage>, ActionError> {
    let ask = |query: InventoryQuery| answer_of(query.command(), &query.to_string());
    parse_inventory(&ask(InventoryQuery::Installed)?, &ask(InventoryQuery::InstalledByHand)?)
}

/// The installed package that `path` came with, or `None` for a file of no
/// package's: `xbps-query -o`.
pub fn owner_of(path: &Path) -> Result<Option<String>, ActionError> {
    let mut command = Command::new(XBPS_QUERY_NAME);
    command.arg("-o").arg(path).env("LC_ALL", "C");
    parse_owner(&answer_of(command, &format!("{XBPS_QUERY_NAME} -o"))?, path)
}

pub(super) fn parse_owner(text: &str, path: &Path) -> Result<Option<String>, ActionError> {
    let owned = format!(": {}", path.display());
    let id = text.lines().find_map(|line| {
        let (id, kind) = line.split_once(&owned)?;
        (kind.starts_with(" (") || kind.starts_with(" -> ")).then_some(id)
    });
    let Some(id) = id else {
        return Ok(None);
    };
    split_pkgver(id).map(|(name, _)| Some(name.to_owned()))
}

pub(super) fn answer_of(mut command: Command, shown: &str) -> Result<String, ActionError> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| ActionError::unavailable(format!("Could not run {shown}: {e}")))?;
    let said = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || has_xbps_stderr_error(&said) {
        return Err(ActionError::unavailable(format!(
            "{shown} failed ({}): {}",
            out.status,
            said.trim()
        )));
    }
    String::from_utf8(out.stdout).map_err(|_| ActionError::corrupt_state(format!("{shown} returned invalid text.")))
}

/// The packages that were installed only for others, that no package needs now
/// and that whatever uses them has to name, each with its files. XBPS knows
/// nothing of the programs it did not install, so one of these may still be in
/// use.
pub fn unneeded_packages() -> Result<BTreeMap<String, PackageFiles>, ActionError> {
    let xbps_query = Path::new(XBPS_QUERY_NAME);
    let names: Vec<String> = run_xbps_ok(xbps_query, &["-O"])?
        .lines()
        .map(|id| split_pkgver(id).map(|(name, _)| name.to_string()))
        .collect::<Result<_, _>>()?;
    let mut unneeded = read_packages(&names, &|args: &[&str]| run_xbps_optional(xbps_query, args))?;
    unneeded.retain(|_, files| files.is_used_by_name());
    Ok(unneeded)
}

/// Parses `xbps-query -Rs` / `-MRs` output, joining each match with the local
/// `installed` version map (`ii` rows only).
pub fn parse_search(text: &str, installed: &HashMap<String, String>) -> Result<Vec<SoftwareSearchHit>, ActionError> {
    let mut hits = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("[*] Updating repository ") {
            continue;
        }
        let (marker, rest) = trimmed
            .split_once(' ')
            .ok_or_else(|| ActionError::corrupt_state(format!("Incomplete XBPS search result: '{line}'.")))?;
        if marker != "[*]" && marker != "[-]" {
            return Err(ActionError::corrupt_state(format!(
                "Unexpected XBPS search result: '{line}'."
            )));
        }
        let rest = rest.trim_start();
        let (id, desc) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let (name, version) = split_pkgver(id)?;
        let installed_version = installed.get(name).cloned();
        hits.push(SoftwareSearchHit {
            name: name.to_owned(),
            version: version.to_owned(),
            description: desc.trim().to_owned(),
            installed: installed_version.is_some(),
            installed_version,
            app: None,
            other_apps: Vec::new(),
        });
    }
    Ok(hits)
}

fn parse_show_record(text: &str) -> Result<(SoftwarePackage, Option<String>), ActionError> {
    let mut pkgname: Option<String> = None;
    let mut pkgver: Option<String> = None;
    let mut description = String::new();
    let mut installed_size: Option<String> = None;
    let mut download_size: Option<String> = None;
    let mut license: Option<String> = None;
    let mut homepage: Option<String> = None;
    let mut repository: Option<String> = None;
    let mut architecture: Option<String> = None;
    let mut state: Option<String> = None;

    for line in text.lines() {
        if line.trim().is_empty()
            || line.starts_with("[*] Updating repository ")
            || line.starts_with(char::is_whitespace)
        {
            continue;
        }
        let Some((key, raw_val)) = line.split_once(':') else {
            return Err(ActionError::corrupt_state(format!(
                "Unexpected XBPS package detail line: '{line}'."
            )));
        };
        let val = raw_val.trim();
        if val.is_empty() {
            continue;
        }
        match key {
            "pkgname" => pkgname = Some(val.to_owned()),
            "pkgver" => pkgver = Some(val.to_owned()),
            "short_desc" => val.clone_into(&mut description),
            "installed_size" => installed_size = Some(val.to_owned()),
            "filename-size" => download_size = Some(val.to_owned()),
            "license" => license = Some(val.to_owned()),
            "homepage" => homepage = Some(val.to_owned()),
            "repository" => repository = Some(val.to_owned()),
            "architecture" => architecture = Some(val.to_owned()),
            "state" => state = Some(val.to_owned()),
            _ => {}
        }
    }

    let pkgver = pkgver.ok_or_else(|| ActionError::corrupt_state("XBPS package details did not include pkgver."))?;
    let (name, version) = split_pkgver(&pkgver)?;
    if let Some(ref declared) = pkgname
        && declared != name
    {
        return Err(ActionError::corrupt_state(format!(
            "XBPS pkgname '{declared}' did not match pkgver '{pkgver}'."
        )));
    }

    Ok((
        SoftwarePackage {
            name: name.to_owned(),
            version: version.to_owned(),
            description,
            installed: false,
            installed_version: None,
            installed_size,
            download_size,
            license,
            homepage,
            repository,
            architecture,
            incomplete: false,
            app: None,
            other_apps: Vec::new(),
        },
        state,
    ))
}

/// Parses `xbps-query -R` (or local `xbps-query`) package details output.
pub fn parse_show(text: &str) -> Result<SoftwarePackage, ActionError> {
    parse_show_record(text).map(|(pkg, _)| pkg)
}

/// Validates an explicit `software search` result limit (`1..=MAX_SEARCH_LIMIT`).
pub fn validate_search_limit(limit: usize) -> Result<usize, ActionError> {
    if limit == 0 || limit > MAX_SEARCH_LIMIT {
        return Err(ActionError::invalid_input(format!(
            "Search limit must be between 1 and {MAX_SEARCH_LIMIT}."
        )));
    }
    Ok(limit)
}

/// Searches Void repositories as the person (no root, no ask), by name and
/// description as XBPS does and by the names of the apps in the packages. The
/// package of that very name comes first, then one with an app of that very
/// name, then those found by an app's name.
pub fn search(query: &str, limit: Option<usize>) -> Result<SoftwareSearchResult, ActionError> {
    search_with(&xbps_query_path(), query, limit)
}

/// Same as [`search`] targeting an explicit `xbps-query` binary path.
pub fn search_with(xbps_query: &Path, query: &str, limit: Option<usize>) -> Result<SoftwareSearchResult, ActionError> {
    search_among(xbps_query, &void_apps::shipped(), query, limit)
}

pub(super) fn search_among(
    xbps_query: &Path,
    void_apps: &VoidApps,
    query: &str,
    limit: Option<usize>,
) -> Result<SoftwareSearchResult, ActionError> {
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(ActionError::invalid_input(format!(
            "Search query exceeds {MAX_QUERY_CHARS} characters."
        )));
    }
    if query.chars().any(char::is_control) {
        return Err(ActionError::invalid_input(
            "Search query must not contain control characters.",
        ));
    }
    if let Some(max) = limit {
        validate_search_limit(max)?;
    }

    let (fetch, mut incomplete) = repository_indexes(xbps_query)?;
    let mode = if fetch { "-MRs" } else { "-Rs" };
    let installed = parse_installed(&run_xbps_ok(xbps_query, &["-l"])?)?;
    let mut ask = |query: &str| {
        let out = run_xbps_raw(xbps_query, &[mode, "--", query])?;
        let (text, partial) = repository_answer(xbps_query, out)?;
        incomplete |= partial;
        parse_search(&text, &installed)
    };
    let mut hits = ask(query)?;
    let named = void_apps.named(query);
    let mut unseen = named.clone();
    for hit in &hits {
        unseen.remove(hit.name.as_str());
    }
    if !unseen.is_empty() {
        let every = ask("")?;
        hits.extend(every.into_iter().filter(|hit| unseen.contains(hit.name.as_str())));
    }
    let asked_for = query.trim().to_lowercase();
    hits.sort_by_cached_key(|hit| {
        let is_it = |name: &str| name.to_lowercase() == asked_for;
        let has_it = void_apps.of(&hit.name).iter().any(|app| is_it(&app.name));
        (!is_it(&hit.name), !has_it, !named.contains(hit.name.as_str()))
    });
    let total = hits.len();
    if let Some(max) = limit
        && hits.len() > max
    {
        hits.truncate(max);
    }
    let truncated = total > hits.len();
    for hit in &mut hits {
        let (app, others) = void_apps.known_by(&hit.name);
        hit.app = app.cloned().map(Box::new);
        hit.other_apps = others.iter().map(|app| app.name.clone()).collect();
    }
    Ok(SoftwareSearchResult {
        query: query.to_owned(),
        packages: hits,
        total,
        truncated,
        incomplete,
    })
}

/// Shows metadata and installed status for one Void package as the person (no
/// root, no ask).
pub fn show(package: &str) -> Result<SoftwarePackage, ActionError> {
    show_with(&xbps_query_path(), package)
}

/// Same as [`show`] targeting an explicit `xbps-query` binary path.
pub fn show_with(xbps_query: &Path, package: &str) -> Result<SoftwarePackage, ActionError> {
    let mut found = look_up(xbps_query, package)?;
    let void_apps = void_apps::shipped();
    let (app, others) = void_apps.known_by(&found.name);
    found.app = app.cloned().map(Box::new);
    found.other_apps = others.to_vec();
    Ok(found)
}

fn look_up(xbps_query: &Path, package: &str) -> Result<SoftwarePackage, ActionError> {
    if !is_valid_xbps_package_selector(package) {
        return Err(ActionError::invalid_input(format!(
            "Invalid XBPS package name '{package}'."
        )));
    }
    let (fetch, missing_local) = repository_indexes(xbps_query)?;
    let mode = if fetch { "-MR" } else { "-R" };
    let out = run_xbps_raw(xbps_query, &[mode, "--", package])?;
    let err = String::from_utf8_lossy(&out.stderr);
    let partial_miss = matches!(out.status.code(), Some(2 | 95))
        && err.lines().any(unopened)
        && !err.lines().any(|line| !unopened(line) && has_xbps_stderr_error(line));
    if !missing(&out) && !partial_miss {
        let (repo_text, incomplete) = repository_answer(xbps_query, out)?;
        let mut pkg = parse_show(&repo_text)?;
        pkg.incomplete = incomplete || missing_local;
        // Query local pkgdb by canonical pkg.name so "<name>-<repo_ver>" still finds older installed versions.
        if let Some(local_text) = run_xbps_optional(xbps_query, &["--", &pkg.name])? {
            let (local_pkg, state) = parse_show_record(&local_text)?;
            if state.as_deref() == Some("installed") {
                pkg.installed = true;
                pkg.installed_version = Some(local_pkg.version);
            }
        }
        return Ok(pkg);
    }
    if let Some(local_text) = run_xbps_optional(xbps_query, &["--", package])? {
        let (mut pkg, state) = parse_show_record(&local_text)?;
        if state.as_deref() == Some("installed") {
            pkg.installed = true;
            pkg.installed_version = Some(pkg.version.clone());
            pkg.incomplete = partial_miss || missing_local;
            return Ok(pkg);
        }
    }
    if partial_miss {
        return Err(xbps_unavailable_error(xbps_query, &out, &err));
    }
    if missing_local {
        return Err(ActionError::unavailable(super::INCOMPLETE_RESULTS));
    }
    Err(ActionError::invalid_input(format!(
        "Package '{package}' was not found."
    )))
}

pub(super) fn settle(
    vendor_apps: &dyn VendorAppsPort,
    chosen: &[String],
    on_output: &mut impl FnMut(OutputStream, &str),
) {
    if let Err(e) = vendor_apps.settle_packages(chosen) {
        on_output(OutputStream::Stderr, &format!("crowbar: {e}\n"));
    }
}

/// Removes the named Void packages, and no other, through Base's root helper
/// at `socket` behind Fulcrum's ask, streaming XBPS output chunks directly to
/// `on_output`. Those that went then leave what `vendor_apps` has noted for
/// its apps, however the act ended.
pub fn remove_at(
    socket: &Path,
    vendor_apps: &dyn VendorAppsPort,
    packages: &[String],
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    validate_packages(packages, "software remove")?;
    let act = RootAct::software_remove(packages);
    let went = root_helper::run_acts_streaming(socket, &[act], &mut on_output);
    settle(vendor_apps, &[], &mut on_output);
    serde_json::from_value(went?)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software remove result from root helper: {e}")))
}

/// Applies available Void system updates, XBPS's own first
/// (`xbps-install -Suy xbps`, then `xbps-install -Suy`), through Base's root
/// helper behind Fulcrum's ask, streaming output directly to `on_output`.
pub fn update(on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    update_at(&root_helper::default_socket_path(), on_output)
}

/// Same as [`update`] targeting an explicit root helper socket path.
pub fn update_at(socket: &Path, on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    let value = root_helper::run_acts_streaming(socket, &[RootAct::software_update()], on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software update result from root helper: {e}")))
}

/// Whether Void's repositories carry a package name, as reported by `xbps-query -R`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Carried {
    Yes,
    No,
    Unknown(String),
}

fn repository_query(name: &str) -> Command {
    let mut command = Command::new(XBPS_QUERY_NAME);
    command
        .arg("-R")
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command
}

fn cannot_run_repository_query(e: &io::Error) -> String {
    format!("cannot run {XBPS_QUERY_NAME}: {e}")
}

fn repository_query_failed(out: &Output) -> String {
    format!(
        "{XBPS_QUERY_NAME} failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

fn carried_from(result: io::Result<Output>) -> Carried {
    match result {
        Err(e) => Carried::Unknown(cannot_run_repository_query(&e)),
        Ok(out) if out.status.success() => Carried::Yes,
        Ok(out) if out.status.code() == Some(2) => Carried::No,
        Ok(out) => Carried::Unknown(repository_query_failed(&out)),
    }
}

/// Asks `xbps-query` from `PATH` whether Void's repositories carry `name`.
pub fn repositories_carry(name: &str) -> Carried {
    carried_from(repository_query(name).output())
}

#[cfg(test)]
mod repository_carry_tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn ended(status: i32, stderr: &[u8]) -> Output {
        Output {
            status: ExitStatus::from_raw(status),
            stdout: Vec::new(),
            stderr: stderr.to_vec(),
        }
    }

    #[test]
    fn the_repositories_are_asked_with_xbps_query_from_the_path() {
        let command = repository_query("restic");
        assert_eq!(command.get_program(), "xbps-query");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["-R", "restic"]);
        assert_eq!(command.get_envs().count(), 0);
    }

    #[test]
    fn repository_query_results_classify_carried_absent_and_unknown() {
        assert_eq!(carried_from(Ok(ended(0, b""))), Carried::Yes);
        assert_eq!(carried_from(Ok(ended(2 << 8, b""))), Carried::No);
        assert_eq!(
            carried_from(Ok(ended(1 << 8, b"  ERROR: failed to fetch\n"))),
            Carried::Unknown("xbps-query failed (exit status: 1): ERROR: failed to fetch".into())
        );
        assert_eq!(
            carried_from(Ok(ended(9, b""))),
            Carried::Unknown("xbps-query failed (signal: 9 (SIGKILL)): ".into())
        );
        assert_eq!(
            carried_from(Err(io::Error::from(io::ErrorKind::NotFound))),
            Carried::Unknown("cannot run xbps-query: entity not found".into())
        );
    }
}
