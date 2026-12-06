// SPDX-License-Identifier: MIT
//! Void package OS actions (`software search`, `software show`,
//! `software install`, `software remove`, `software update`, ADR 0049 & ADR 0054).

use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::root_helper::{OutputStream, is_valid_xbps_package_name};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MAX_PACKAGES: usize = 64;

/// Default path to Void's read-only XBPS package query tool.
pub const DEFAULT_XBPS_QUERY: &str = "/usr/bin/xbps-query";

/// Environment variable overriding [`DEFAULT_XBPS_QUERY`] (useful for tests).
pub const ENV_XBPS_QUERY: &str = "CROWBAR_XBPS_QUERY";

/// Default search result cap applied by `crowbar software search` so broad
/// queries stay comfortably below Lever's 256 KiB output limit.
pub const DEFAULT_SEARCH_LIMIT: usize = 200;

/// Maximum explicit `limit` accepted by `crowbar software search`.
pub const MAX_SEARCH_LIMIT: usize = 500;

/// Maximum character length of a `software search` query string.
pub const MAX_QUERY_CHARS: usize = 256;

fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Returns true if `selector` is a well-formed Void XBPS package name or
/// `<name>-<version>` selector (may include `~` in versions) that cannot be
/// parsed as an option.
pub fn is_valid_xbps_package_selector(selector: &str) -> bool {
    !selector.is_empty()
        && selector.len() <= 128
        && selector.as_bytes()[0].is_ascii_alphanumeric()
        && selector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+~-".contains(&b))
}

/// Arguments for `software search`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareSearchArgs {
    pub query: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub limit: Option<usize>,
}

/// Arguments for `software show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareShowArgs {
    pub package: String,
}

/// One repository package matched by `software search`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareSearchHit {
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub installed_version: Option<String>,
}

/// Result returned by `software search`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareSearchResult {
    pub query: String,
    pub packages: Vec<SoftwareSearchHit>,
    pub total: usize,
    pub truncated: bool,
}

/// Package metadata returned by `software show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwarePackage {
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub installed_size: Option<String>,
    pub download_size: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub architecture: Option<String>,
}

/// Arguments for `software install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareInstallArgs {
    pub packages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
}

/// Arguments for `software remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareRemoveArgs {
    pub packages: Vec<String>,
}

/// Empty arguments object for `software update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareUpdateArgs {}

/// Result returned after a Void package transaction succeeds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareResult {
    pub action: String,
    #[serde(default)]
    pub packages: Vec<String>,
    pub exit_code: i32,
}

fn validate_packages(packages: &[String], action: &str) -> Result<(), ActionError> {
    if packages.is_empty() || packages.len() > MAX_PACKAGES {
        return Err(ActionError::invalid_input(format!(
            "Action '{action}' takes between 1 and {MAX_PACKAGES} package names."
        )));
    }
    for name in packages {
        if !is_valid_xbps_package_name(name) {
            return Err(ActionError::invalid_input(format!(
                "Invalid XBPS package name '{name}'."
            )));
        }
    }
    Ok(())
}

/// Path to the `xbps-query` binary (`CROWBAR_XBPS_QUERY` when set and
/// non-empty, otherwise [`DEFAULT_XBPS_QUERY`]).
pub fn xbps_query_path() -> PathBuf {
    match std::env::var_os(ENV_XBPS_QUERY) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(DEFAULT_XBPS_QUERY),
    }
}

fn split_pkgver(id: &str) -> Result<(&str, &str), ActionError> {
    id.rsplit_once('-')
        .filter(|(name, version)| is_valid_xbps_package_name(name) && !version.is_empty())
        .ok_or_else(|| ActionError::corrupt_state(format!("Invalid XBPS package identifier: '{id}'.")))
}

fn has_xbps_stderr_error(stderr: &str) -> bool {
    stderr
        .lines()
        .any(|line| line.starts_with("ERROR:") || line.contains("failed to fetch"))
}

fn xbps_unavailable_error(xbps_query: &Path, out: &Output, err: &str) -> ActionError {
    let detail = if err.trim().is_empty() {
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else {
        err.trim().to_string()
    };
    let name = xbps_query.file_name().and_then(|s| s.to_str()).unwrap_or("xbps-query");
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

fn run_xbps_optional(xbps_query: &Path, args: &[&str]) -> Result<Option<String>, ActionError> {
    let out = run_xbps_raw(xbps_query, args)?;
    let err = String::from_utf8_lossy(&out.stderr);
    // Check mirror/fetch diagnostics before treating exit code 2 (ENOENT) as missing.
    if has_xbps_stderr_error(&err) {
        return Err(xbps_unavailable_error(xbps_query, &out, &err));
    }
    if out.status.code() == Some(2) && err.trim().is_empty() {
        return Ok(None);
    }
    if !out.status.success() {
        return Err(xbps_unavailable_error(xbps_query, &out, &err));
    }
    decode_xbps_stdout(xbps_query, out.stdout).map(Some)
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
    let text = run_xbps_ok(xbps_query, &["-L"])?;
    parse_repos_need_index(&text)
}

/// Parses `xbps-query -l` output into a map from package name to installed
/// version for fully installed (`ii`) packages.
pub fn parse_installed(text: &str) -> Result<HashMap<String, String>, ActionError> {
    let mut installed = HashMap::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (status, rest) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| ActionError::corrupt_state(format!("Incomplete XBPS inventory row: '{line}'.")))?;
        if !matches!(status, "ii" | "uu" | "hr" | "??") {
            return Err(ActionError::corrupt_state(format!(
                "Unexpected XBPS package state '{status}'."
            )));
        }
        let rest = rest.trim_start();
        let (id, _) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let (name, version) = split_pkgver(id)?;
        if status == "ii" {
            installed.insert(name.to_owned(), version.to_owned());
        }
    }
    Ok(installed)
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
            "short_desc" => description = val.to_owned(),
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

/// Searches Void repositories as the person (no root, no ask).
pub fn search(query: &str, limit: Option<usize>) -> Result<SoftwareSearchResult, ActionError> {
    search_with(&xbps_query_path(), query, limit)
}

/// Same as [`search`] targeting an explicit `xbps-query` binary path.
pub fn search_with(xbps_query: &Path, query: &str, limit: Option<usize>) -> Result<SoftwareSearchResult, ActionError> {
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

    let mode = if needs_index_with(xbps_query)? { "-MRs" } else { "-Rs" };
    let search_text = run_xbps_ok(xbps_query, &[mode, "--", query])?;
    let has_rows = search_text.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty() && !trimmed.starts_with("[*] Updating repository ")
    });
    let installed = if has_rows {
        parse_installed(&run_xbps_ok(xbps_query, &["-l"])?)?
    } else {
        HashMap::new()
    };
    let mut hits = parse_search(&search_text, &installed)?;
    let total = hits.len();
    if let Some(max) = limit
        && hits.len() > max
    {
        hits.truncate(max);
    }
    let truncated = total > hits.len();
    Ok(SoftwareSearchResult {
        query: query.to_owned(),
        packages: hits,
        total,
        truncated,
    })
}

/// Shows metadata and installed status for one Void package as the person (no
/// root, no ask).
pub fn show(package: &str) -> Result<SoftwarePackage, ActionError> {
    show_with(&xbps_query_path(), package)
}

/// Same as [`show`] targeting an explicit `xbps-query` binary path.
pub fn show_with(xbps_query: &Path, package: &str) -> Result<SoftwarePackage, ActionError> {
    if !is_valid_xbps_package_selector(package) {
        return Err(ActionError::invalid_input(format!(
            "Invalid XBPS package name '{package}'."
        )));
    }
    let mode = if needs_index_with(xbps_query)? { "-MR" } else { "-R" };
    if let Some(repo_text) = run_xbps_optional(xbps_query, &[mode, "--", package])? {
        let mut pkg = parse_show(&repo_text)?;
        // Query local pkgdb with canonical pkg.name so `<name>-<repo_version>`
        // still finds an older installed version.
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
            return Ok(pkg);
        }
    }
    Err(ActionError::invalid_input(format!(
        "Package '{package}' was not found."
    )))
}

/// Installs one or more Void packages through Base's root helper behind
/// Fulcrum's ask, streaming XBPS output chunks directly to `on_output`.
pub fn install(
    packages: &[String],
    sync: Option<bool>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    install_at(&root_helper::default_socket_path(), packages, sync, on_output)
}

/// Same as [`install`] targeting an explicit root helper socket path.
pub fn install_at(
    socket: &Path,
    packages: &[String],
    sync: Option<bool>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    validate_packages(packages, "software install")?;
    let mut map = Map::new();
    map.insert("packages".into(), json!(packages));
    if let Some(sync) = sync {
        map.insert("sync".into(), Value::Bool(sync));
    }
    let value = root_helper::run_action_streaming(socket, "software", "install", Value::Object(map), on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software install result from root helper: {e}")))
}

/// Removes one or more Void packages recursively through Base's root helper
/// behind Fulcrum's ask, streaming XBPS output chunks directly to `on_output`.
pub fn remove(packages: &[String], on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    remove_at(&root_helper::default_socket_path(), packages, on_output)
}

/// Same as [`remove`] targeting an explicit root helper socket path.
pub fn remove_at(
    socket: &Path,
    packages: &[String],
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    validate_packages(packages, "software remove")?;
    let value =
        root_helper::run_action_streaming(socket, "software", "remove", json!({ "packages": packages }), on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software remove result from root helper: {e}")))
}

/// Applies available Void system updates (`xbps-install -Suy`) through Base's
/// root helper behind Fulcrum's ask, streaming output directly to `on_output`.
pub fn update(on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    update_at(&root_helper::default_socket_path(), on_output)
}

/// Same as [`update`] targeting an explicit root helper socket path.
pub fn update_at(socket: &Path, on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    let value = root_helper::run_action_streaming(socket, "software", "update", json!({}), on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software update result from root helper: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootReply, RootRequest};
    use std::collections::HashMap;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp").join(format!("cb-act-sw-{}-{label}-{id}.sock", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn install_streams_output_and_returns_typed_result() {
        let sock = TempSocket::new("install");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            assert_eq!(
                req,
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "software".into(),
                        act: "install".into(),
                        args: json!({ "packages": ["ripgrep"] }),
                    },
                    thread_id: None,
                }
            );
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "Installing ripgrep...\n".into(),
                    },
                    deadline,
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({
                            "action": "install",
                            "packages": ["ripgrep"],
                            "exit_code": 0
                        }),
                    },
                    deadline,
                )
                .unwrap();
        });

        let mut chunks = Vec::new();
        let res = install_at(&sock.0, &["ripgrep".into()], None, |stream, text| {
            chunks.push((stream, text.to_string()));
        })
        .unwrap();
        server.join().unwrap();
        assert_eq!(res.action, "install");
        assert_eq!(res.packages, vec!["ripgrep"]);
        assert_eq!(res.exit_code, 0);
        assert_eq!(chunks, vec![(OutputStream::Stdout, "Installing ripgrep...\n".into())]);
    }

    #[test]
    fn rejects_invalid_package_names_locally() {
        let missing = TempSocket::new("invalid");
        let err = install_at(&missing.0, &["--repository".into()], None, |_, _| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        let err = remove_at(&missing.0, &[], |_, _| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
    }

    fn write_fake_xbps_query(dir: &Path, script_body: &str) -> PathBuf {
        let script = dir.join(format!("fake-xbps-query-{}.sh", unique()));
        write_script(&script, &format!("#!/bin/sh\nset -eu\n{script_body}\n"));
        script
    }

    fn unique() -> usize {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        SEQ.fetch_add(1, Ordering::Relaxed)
    }

    /// Writes an executable script from a child `sh`, so the only descriptor
    /// open for writing it lives in that child. Written from this process,
    /// another test thread's fork could inherit the descriptor before its
    /// exec, and running the script then fails with "Text file busy".
    fn write_script(path: &Path, content: &str) {
        use std::io::Write;
        let mut child = Command::new("/bin/sh")
            .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(content.as_bytes()).unwrap();
        assert!(child.wait().unwrap().success(), "could not write {}", path.display());
    }

    #[test]
    fn a_fake_script_runs_while_other_threads_start_programs() {
        let dir = TempDir::new("busy");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let spawners: Vec<_> = (0..4)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let _ = Command::new("/bin/true").status();
                    }
                })
            })
            .collect();
        let failures: Vec<String> = (0..300)
            .filter_map(|_| {
                let script = write_fake_xbps_query(&dir.0, "exit 0");
                Command::new(&script).status().err().map(|e| e.to_string())
            })
            .collect();
        stop.store(true, Ordering::Relaxed);
        for spawner in spawners {
            spawner.join().unwrap();
        }
        assert!(
            failures.is_empty(),
            "{} of 300 runs failed: {:?}",
            failures.len(),
            failures.first()
        );
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("cb-act-sw-dir-{}-{label}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parse_repos_need_index_detects_missing_indexes_and_empty_config() {
        assert!(!parse_repos_need_index("14809 https://repo-default.voidlinux.org/current (RSA signed)\n").unwrap());
        assert!(
            parse_repos_need_index(
                "14809 https://repo-default.voidlinux.org/current (RSA signed)\n\
                 -1 https://repo-default.voidlinux.org/current/nonfree (RSA signed)\n"
            )
            .unwrap()
        );
        assert_eq!(
            parse_repos_need_index("   \n\t").unwrap_err().kind,
            ErrorKind::Unavailable
        );
    }

    #[test]
    fn parse_installed_handles_all_xbps_states_and_rejects_corrupt_lines() {
        let parsed = parse_installed(
            "ii base-minimal-0.3_3   Base system\n\
             uu zip-3.0_6\n\
             hr old-1_1 Old tool\n\
             ?? test-2_1 Test\n",
        )
        .unwrap();
        assert_eq!(parsed.get("base-minimal").map(String::as_str), Some("0.3_3"));
        assert_eq!(parsed.get("zip"), None);
        assert_eq!(parsed.get("old"), None);
        assert_eq!(parsed.get("test"), None);
        assert!(parse_installed("").unwrap().is_empty());

        for bad in ["unexpected", "ii no_version", "XX base-1_1"] {
            assert_eq!(
                parse_installed(bad).unwrap_err().kind,
                ErrorKind::CorruptState,
                "bad line: {bad:?}"
            );
        }
    }

    #[test]
    fn parse_search_handles_installed_available_empty_and_malformed_lines() {
        let installed = HashMap::from([("a-lib".into(), "1_1".into()), ("ripgrep".into(), "16.0.0_1".into())]);
        let hits = parse_search(
            "[*] Updating repository `https://repo-default.voidlinux.org/current/x86_64-repodata' ...\n\
             [*] ripgrep-16.0.0_1      Fast search tool\n\
             [-] a-lib-2_1             My library\n\
             [*] halfrem-1_1           Half-removed entry\n\
             [-] tree-2.3.2_1          Recursive directory listing\n",
            &installed,
        )
        .unwrap();
        assert_eq!(hits.len(), 4);
        assert_eq!(
            hits[0],
            SoftwareSearchHit {
                name: "ripgrep".into(),
                version: "16.0.0_1".into(),
                description: "Fast search tool".into(),
                installed: true,
                installed_version: Some("16.0.0_1".into()),
            }
        );
        assert_eq!(
            hits[1],
            SoftwareSearchHit {
                name: "a-lib".into(),
                version: "2_1".into(),
                description: "My library".into(),
                installed: true,
                installed_version: Some("1_1".into()),
            }
        );
        assert_eq!(
            hits[2],
            SoftwareSearchHit {
                name: "halfrem".into(),
                version: "1_1".into(),
                description: "Half-removed entry".into(),
                installed: false,
                installed_version: None,
            }
        );
        assert_eq!(
            hits[3],
            SoftwareSearchHit {
                name: "tree".into(),
                version: "2.3.2_1".into(),
                description: "Recursive directory listing".into(),
                installed: false,
                installed_version: None,
            }
        );

        assert!(parse_search("", &installed).unwrap().is_empty());
        assert!(
            parse_search(
                "[*] Updating repository `https://example.org/x86_64-repodata' ...\n",
                &installed
            )
            .unwrap()
            .is_empty()
        );
        for bad in ["incomplete", "[!] bad-1_1 desc", "[-] broken_pkgver desc"] {
            assert_eq!(
                parse_search(bad, &installed).unwrap_err().kind,
                ErrorKind::CorruptState,
                "bad search line: {bad:?}"
            );
        }
    }

    #[test]
    fn parse_show_reads_metadata_skips_indented_lists_and_rejects_corrupt_output() {
        let full = "\
[*] Updating repository `https://repo-default.voidlinux.org/current/x86_64-repodata' ...
architecture: x86_64
changelog: https://codeberg.org/dnkl/foot/raw/branch/master/CHANGELOG.md
conf_files:
\t/etc/xdg/foot/foot.ini
filename-sha256: abc362
filename-size: 361KB
homepage: https://codeberg.org/dnkl/foot
installed_size: 975KB
license: MIT
maintainer: Andrew J. Hesford <ajh@sideband.org>
pkgname: foot
pkgver: foot-1.28.0_1
provides:
\tcmd:foot-1.28.0_1
\tcmd:footclient-1.28.0_1
repository: https://repo-default.voidlinux.org/current
run_depends:
\tfoot-terminfo>=1.28.0_1
\tfont:monospace>=0
short_desc: Fast terminal emulator: Wayland native
sourcepkg: foot
";
        let pkg = parse_show(full).unwrap();
        assert_eq!(
            pkg,
            SoftwarePackage {
                name: "foot".into(),
                version: "1.28.0_1".into(),
                description: "Fast terminal emulator: Wayland native".into(),
                installed: false,
                installed_version: None,
                installed_size: Some("975KB".into()),
                download_size: Some("361KB".into()),
                license: Some("MIT".into()),
                homepage: Some("https://codeberg.org/dnkl/foot".into()),
                repository: Some("https://repo-default.voidlinux.org/current".into()),
                architecture: Some("x86_64".into()),
            }
        );

        let minimal = "pkgname: tiny\npkgver: tiny-1.0_1\n";
        let min_pkg = parse_show(minimal).unwrap();
        assert_eq!(min_pkg.name, "tiny");
        assert_eq!(min_pkg.version, "1.0_1");
        assert_eq!(min_pkg.description, "");
        assert_eq!(min_pkg.homepage, None);
        assert_eq!(min_pkg.installed_size, None);

        for bad in [
            "",
            "pkgname: foo\n",
            "pkgname: other\npkgver: foo-1_1\n",
            "pkgver: badpkgver\n",
            "pkgver: foo-1_1\ngarbage without colon\n",
        ] {
            assert_eq!(
                parse_show(bad).unwrap_err().kind,
                ErrorKind::CorruptState,
                "bad show output: {bad:?}"
            );
        }
    }

    #[test]
    fn search_with_handles_indexes_limits_empty_results_and_errors() {
        let dir = TempDir::new("search");
        let log = dir.0.join("calls.log");
        let script = write_fake_xbps_query(
            &dir.0,
            &format!(
                r#"
echo "$*" >> "{log}"
case "${{1:-}}" in
  -L)
    echo "14809 https://repo.example.org/current (RSA signed)"
    ;;
  -Rs)
    if [ "${{2:-}}" != "--" ]; then
      echo "ERROR: expected -- separator" >&2
      exit 1
    fi
    q="${{3:-}}"
    case "$q" in
      ripgrep)
        echo "[*] ripgrep-16.0.0_1      Fast search tool"
        echo "[-] ripgrep-all-0.10.10_1 Search PDFs and archives"
        ;;
      halfrem)
        echo "[*] halfrem-1_1           Half-removed package"
        ;;
      -dash)
        echo "[-] dash-pkg-1.0_1        Handles leading dash"
        ;;
      many)
        echo "[*] alpha-1_1 First"
        echo "[-] beta-2_1  Second"
        echo "[-] gamma-3_1 Third"
        ;;
      nothing|é*)
        ;;
    esac
    ;;
  -l)
    echo "ii ripgrep-16.0.0_1 Fast search tool"
    echo "ii alpha-0.9_1      First older"
    echo "hr halfrem-1_1      Half-removed package"
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 1
    ;;
esac
"#,
                log = log.display()
            ),
        );

        let res = search_with(&script, "ripgrep", None).unwrap();
        assert_eq!(res.query, "ripgrep");
        assert_eq!(res.total, 2);
        assert!(!res.truncated);
        assert!(res.packages[0].installed);
        assert_eq!(res.packages[0].installed_version.as_deref(), Some("16.0.0_1"));
        assert!(!res.packages[1].installed);

        // Half-removed `hr` entries marked `[*]` by `xbps-query -Rs` must not report as installed.
        let halfrem = search_with(&script, "halfrem", None).unwrap();
        assert_eq!(halfrem.total, 1);
        assert!(!halfrem.packages[0].installed);
        assert_eq!(halfrem.packages[0].installed_version, None);

        // Leading-dash query safely passes `--`.
        let dash = search_with(&script, "-dash", None).unwrap();
        assert_eq!(dash.total, 1);
        assert_eq!(dash.packages[0].name, "dash-pkg");

        // No results returns Ok with total = 0.
        let empty = search_with(&script, "nothing", None).unwrap();
        assert!(empty.packages.is_empty());
        assert_eq!(empty.total, 0);
        assert!(!empty.truncated);

        // Multi-byte UTF-8 query up to MAX_QUERY_CHARS characters succeeds.
        assert!(search_with(&script, &"é".repeat(MAX_QUERY_CHARS), None).is_ok());

        // Limit truncates packages while preserving total and reporting truncated = true.
        let limited = search_with(&script, "many", Some(2)).unwrap();
        assert_eq!(limited.total, 3);
        assert!(limited.truncated);
        assert_eq!(limited.packages.len(), 2);
        assert_eq!(limited.packages[0].installed_version.as_deref(), Some("0.9_1"));

        // Local validation rejects bad queries and out-of-range limits without invoking xbps-query.
        let log_before = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            search_with(&script, "a\nb", None).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(
            search_with(&script, &"é".repeat(MAX_QUERY_CHARS + 1), None)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(
            search_with(&script, "ripgrep", Some(0)).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(
            search_with(&script, "ripgrep", Some(MAX_SEARCH_LIMIT + 1))
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap(), log_before);

        // Missing binary returns Unavailable.
        assert_eq!(
            search_with(&dir.0.join("no-such-xbps-query"), "ripgrep", None)
                .unwrap_err()
                .kind,
            ErrorKind::Unavailable
        );
    }

    #[test]
    fn search_with_uses_memory_sync_for_unindexed_repo_and_flags_mirror_errors() {
        let dir = TempDir::new("search-env");
        let script = write_fake_xbps_query(
            &dir.0,
            r#"
case "${1:-}" in
  -L) echo "-1 https://repo.example.org/current" ;;
  -MRs)
    if [ "${3:-}" = "mirrorerr" ]; then
      echo "ERROR: failed to fetch repodata" >&2
      exit 0
    fi
    echo "[-] tree-2.3.2_1 Recursive directory listing"
    ;;
  -Rs)
    echo "expected -MRs when -L reports -1" >&2
    exit 1
    ;;
  -l) ;;
  *) exit 1 ;;
esac
"#,
        );
        let ok = search_with(&script, "tree", None).unwrap();
        assert_eq!(ok.total, 1);
        assert_eq!(ok.packages[0].name, "tree");

        let err = search_with(&script, "mirrorerr", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("failed to fetch"), "{}", err.message);
    }

    #[test]
    fn show_with_handles_installed_older_available_local_only_missing_and_errors() {
        let dir = TempDir::new("show");
        let log = dir.0.join("show.log");
        let script = write_fake_xbps_query(
            &dir.0,
            &format!(
                r#"
echo "$*" >> "{log}"
case "${{1:-}}" in
  -L)
    echo "14809 https://repo.example.org/current (RSA signed)"
    ;;
  -R)
    [ "${{2:-}}" = "--" ] || exit 1
    case "${{3:-}}" in
      ripgrep)
        echo "pkgname: ripgrep"
        echo "pkgver: ripgrep-16.0.0_1"
        echo "short_desc: Fast search tool"
        echo "installed_size: 5388KB"
        echo "filename-size: 1692KB"
        echo "license: MIT"
        ;;
      a-lib-2_1)
        echo "pkgname: a-lib"
        echo "pkgver: a-lib-2_1"
        echo "short_desc: Library"
        echo "installed_size: 200KB"
        echo "filename-size: 50KB"
        echo "license: BSD-2-Clause"
        ;;
      tree)
        echo "pkgname: tree"
        echo "pkgver: tree-2.3.2_1"
        echo "short_desc: Recursive directory listing"
        echo "installed_size: 114KB"
        echo "filename-size: 48KB"
        echo "license: GPL-2.0-or-later"
        ;;
      unp|unp-2.0~pre9_1)
        echo "pkgname: unp"
        echo "pkgver: unp-2.0~pre9_1"
        echo "short_desc: Unpack almost anything"
        echo "installed_size: 44KB"
        echo "filename-size: 16KB"
        echo "license: GPL-2.0-only"
        ;;
      halfrem-repo)
        echo "pkgname: halfrem-repo"
        echo "pkgver: halfrem-repo-1.0_1"
        echo "short_desc: Available after partial removal"
        ;;
      unpacked-repo)
        echo "pkgname: unpacked-repo"
        echo "pkgver: unpacked-repo-1.0_1"
        echo "short_desc: Unpacked but not configured"
        ;;
      broken-repo)
        echo "pkgname: broken-repo"
        echo "pkgver: broken-repo-1.0_1"
        echo "short_desc: Broken state in pkgdb"
        ;;
      notinst-repo)
        echo "pkgname: notinst-repo"
        echo "pkgver: notinst-repo-1.0_1"
        echo "short_desc: Not installed entry in pkgdb"
        ;;
      mirror-fail)
        echo "ERROR: failed to open repository: connection reset" >&2
        exit 2
        ;;
      *)
        exit 2
        ;;
    esac
    ;;
  --)
    case "${{2:-}}" in
      ripgrep)
        echo "pkgname: ripgrep"
        echo "pkgver: ripgrep-16.0.0_1"
        echo "state: installed"
        ;;
      a-lib)
        echo "pkgname: a-lib"
        echo "pkgver: a-lib-1_1"
        echo "state: installed"
        ;;
      local-only)
        echo "pkgname: local-only"
        echo "pkgver: local-only-1.0_1"
        echo "short_desc: Locally built package"
        echo "installed_size: 10KB"
        echo "state: installed"
        ;;
      halfrem-repo)
        echo "pkgname: halfrem-repo"
        echo "pkgver: halfrem-repo-1.0_1"
        echo "state: half-removed"
        ;;
      unpacked-repo)
        echo "pkgname: unpacked-repo"
        echo "pkgver: unpacked-repo-1.0_1"
        echo "state: unpacked"
        ;;
      broken-repo)
        echo "pkgname: broken-repo"
        echo "pkgver: broken-repo-1.0_1"
        echo "state: broken"
        ;;
      notinst-repo)
        echo "pkgname: notinst-repo"
        echo "pkgver: notinst-repo-1.0_1"
        echo "state: not-installed"
        ;;
      halfrem-only)
        echo "pkgname: halfrem-only"
        echo "pkgver: halfrem-only-1.0_1"
        echo "state: half-removed"
        ;;
      notinst-only)
        echo "pkgname: notinst-only"
        echo "pkgver: notinst-only-1.0_1"
        echo "state: not-installed"
        ;;
      *)
        exit 2
        ;;
    esac
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 1
    ;;
esac
"#,
                log = log.display()
            ),
        );

        // 1. In repo and installed at the same version.
        let rg = show_with(&script, "ripgrep").unwrap();
        assert!(rg.installed);
        assert_eq!(rg.version, "16.0.0_1");
        assert_eq!(rg.installed_version.as_deref(), Some("16.0.0_1"));
        assert_eq!(rg.installed_size.as_deref(), Some("5388KB"));
        assert_eq!(rg.download_size.as_deref(), Some("1692KB"));
        assert_eq!(rg.license.as_deref(), Some("MIT"));

        // 2. Queried by `<name>-<repo_ver>` when an older version is installed locally.
        let alib = show_with(&script, "a-lib-2_1").unwrap();
        assert_eq!(alib.name, "a-lib");
        assert_eq!(alib.version, "2_1");
        assert!(alib.installed);
        assert_eq!(alib.installed_version.as_deref(), Some("1_1"));

        // 2b. Prerelease version selectors containing `~` are accepted.
        let unp = show_with(&script, "unp-2.0~pre9_1").unwrap();
        assert_eq!(unp.name, "unp");
        assert_eq!(unp.version, "2.0~pre9_1");
        assert!(!unp.installed);
        assert_eq!(unp.license.as_deref(), Some("GPL-2.0-only"));

        // 3. Available in repo, not installed locally.
        let tree = show_with(&script, "tree").unwrap();
        assert!(!tree.installed);
        assert_eq!(tree.installed_version, None);
        assert_eq!(tree.version, "2.3.2_1");

        // 4. Not in repo, present in local pkgdb.
        let local = show_with(&script, "local-only").unwrap();
        assert!(local.installed);
        assert_eq!(local.installed_version.as_deref(), Some("1.0_1"));

        // 4b. Non-`installed` XBPS states (`half-removed`, `unpacked`, `broken`, `not-installed`)
        // are never reported as installed; local-only non-installed records fail as not found.
        for name in ["halfrem-repo", "unpacked-repo", "broken-repo", "notinst-repo"] {
            let pkg = show_with(&script, name).unwrap();
            assert!(!pkg.installed, "{name} should not report installed");
            assert_eq!(pkg.installed_version, None, "{name}");
        }
        for name in ["halfrem-only", "notinst-only"] {
            assert_eq!(show_with(&script, name).unwrap_err().kind, ErrorKind::InvalidInput);
        }

        // 5. Missing from both repo and local DB -> InvalidInput.
        let missing = show_with(&script, "nonexistent").unwrap_err();
        assert_eq!(missing.kind, ErrorKind::InvalidInput);

        // 6. Exit 2 with ERROR: on stderr -> Unavailable (never masked as not found).
        let mirror_err = show_with(&script, "mirror-fail").unwrap_err();
        assert_eq!(mirror_err.kind, ErrorKind::Unavailable);

        // 7. Invalid package name rejected locally without invoking xbps-query.
        let log_before = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            show_with(&script, "--repository").unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap(), log_before);
    }
}
