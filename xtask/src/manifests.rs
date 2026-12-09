// SPDX-License-Identifier: MIT
//! The manifests and configuration files of both workspaces: lints, shared
//! dependencies, and the files that must be one or the same.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const EXCLUDED_DIRS: &[&str] = &[".git", "target", ".lab", "gpui-source"];

const RUSTFMT_CONFIG_NAMES: &[&str] = &["rustfmt.toml", ".rustfmt.toml"];

/// The one name of the Cargo feature that turns on what exists for tests
/// alone, in every crate of both workspaces. `source::cfg_requires_tests`
/// reads a `cfg` of this feature as test code, and no other.
const TEST_FEATURE: &str = "test-support";

/// Manifests that still declare a feature for tests under another name,
/// each as its path from the repository root and the feature. No other
/// manifest may, and an entry whose manifest no longer declares the feature
/// must leave the list, so it can only shrink.
const TEST_FEATURES_STILL_NAMED_OTHERWISE: &[(&str, &str)] = &[];

pub(crate) fn read_toml(path: &Path) -> Result<toml::Table, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    toml::from_str::<toml::Table>(&text).map_err(|err| format!("invalid TOML in {}: {err}", path.display()))
}

/// Expands `[workspace] members` (and applies `[workspace] exclude`) from
/// `manifest` rooted at `repo_root`, matching Cargo's glob expansion.
/// Literal members pass through as written; glob patterns (`*`, `?`, `[`,
/// `**`) match directories under `repo_root` that contain a `Cargo.toml`.
pub(crate) fn workspace_members(repo_root: &Path, manifest: &toml::Table) -> Result<Vec<String>, String> {
    let workspace = manifest
        .get("workspace")
        .and_then(toml::Value::as_table)
        .ok_or("the workspace manifest lists no members")?;
    let raw_members = workspace
        .get("members")
        .and_then(toml::Value::as_array)
        .ok_or("the workspace manifest lists no members")?;
    let excludes: Vec<String> = workspace
        .get("exclude")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(normalize_member_pattern)
        .filter(|pattern| !pattern.is_empty())
        .collect();

    let mut expanded = BTreeSet::new();
    for raw in raw_members.iter().filter_map(toml::Value::as_str) {
        let pattern = normalize_member_pattern(raw);
        if pattern.is_empty() {
            continue;
        }
        if has_glob_meta(&pattern) {
            let mut matched = Vec::new();
            let segments: Vec<&str> = pattern.split('/').collect();
            expand_glob(repo_root, &segments, &mut matched)?;
            for dir in matched {
                if dir.join("Cargo.toml").is_file()
                    && let Ok(rel) = dir.strip_prefix(repo_root)
                {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    if !is_excluded(&rel, &excludes) {
                        expanded.insert(rel);
                    }
                }
            }
        } else if !is_excluded(&pattern, &excludes) {
            expanded.insert(pattern);
        }
    }
    Ok(expanded.into_iter().collect())
}

fn normalize_member_pattern(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    trimmed.strip_prefix("./").unwrap_or(trimmed).to_owned()
}

fn has_glob_meta(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

fn is_excluded(member: &str, excludes: &[String]) -> bool {
    let member_segs: Vec<&str> = member.split('/').collect();
    excludes.iter().any(|exclude| {
        let excl_segs: Vec<&str> = exclude.split('/').collect();
        path_matches_glob(&member_segs, &excl_segs)
            || (!has_glob_meta(exclude)
                && member
                    .strip_prefix(exclude.as_str())
                    .is_some_and(|rest| rest.starts_with('/')))
    })
}

fn expand_glob(current: &Path, segments: &[&str], matched: &mut Vec<PathBuf>) -> Result<(), String> {
    let Some((&head, tail)) = segments.split_first() else {
        if current.is_dir() {
            matched.push(current.to_path_buf());
        }
        return Ok(());
    };
    if head == "**" {
        expand_glob(current, tail, matched)?;
        if current.is_dir() {
            for entry in read_child_dirs(current)? {
                let name = entry.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                if EXCLUDED_DIRS.contains(&name) {
                    continue;
                }
                expand_glob(&entry, segments, matched)?;
            }
        }
        return Ok(());
    }
    if !has_glob_meta(head) {
        let next = current.join(head);
        if next.is_dir() {
            expand_glob(&next, tail, matched)?;
        }
        return Ok(());
    }
    if !current.is_dir() {
        return Ok(());
    }
    for entry in read_child_dirs(current)? {
        if let Some(name) = entry.file_name().and_then(|n| n.to_str())
            && segment_matches_glob(name, head)
        {
            expand_glob(&entry, tail, matched)?;
        }
    }
    Ok(())
}

fn read_child_dirs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("failed to read directory {}: {err}", dir.display()))?;
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| format!("failed to inspect entry in {}: {err}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn path_matches_glob(path: &[&str], pattern: &[&str]) -> bool {
    match (path.split_first(), pattern.split_first()) {
        (None, None) => true,
        (_, Some((&"**", rest))) => {
            path_matches_glob(path, rest)
                || path
                    .split_first()
                    .is_some_and(|(_, tail)| path_matches_glob(tail, pattern))
        }
        (Some((p_head, p_tail)), Some((g_head, g_tail))) => {
            segment_matches_glob(p_head, g_head) && path_matches_glob(p_tail, g_tail)
        }
        _ => false,
    }
}

fn segment_matches_glob(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    match_chars(&t, &p)
}

fn match_chars(text: &[char], pattern: &[char]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some('*') => {
            let mut rest = &pattern[1..];
            while rest.first() == Some(&'*') {
                rest = &rest[1..];
            }
            for i in 0..=text.len() {
                if match_chars(&text[i..], rest) {
                    return true;
                }
            }
            false
        }
        Some('?') => !text.is_empty() && match_chars(&text[1..], &pattern[1..]),
        Some('[') => {
            let Some(&ch) = text.first() else {
                return false;
            };
            let Some((matched, next_pattern)) = match_bracket(ch, &pattern[1..]) else {
                return ch == '[' && match_chars(&text[1..], &pattern[1..]);
            };
            matched && match_chars(&text[1..], next_pattern)
        }
        Some(&lit) => text.first() == Some(&lit) && match_chars(&text[1..], &pattern[1..]),
    }
}

fn match_bracket(ch: char, pattern: &[char]) -> Option<(bool, &[char])> {
    let (negated, mut idx) = match pattern.first() {
        Some('!' | '^') => (true, 1),
        _ => (false, 0),
    };
    let mut found = false;
    let start = idx;
    while idx < pattern.len() {
        if pattern[idx] == ']' && idx > start {
            return Some((if negated { !found } else { found }, &pattern[idx + 1..]));
        }
        if idx + 2 < pattern.len() && pattern[idx + 1] == '-' && pattern[idx + 2] != ']' {
            if ch >= pattern[idx] && ch <= pattern[idx + 2] {
                found = true;
            }
            idx += 3;
        } else {
            if ch == pattern[idx] {
                found = true;
            }
            idx += 1;
        }
    }
    None
}

pub(crate) fn check_member_manifests(repo_root: &Path, manifests: &[PathBuf], errors: &mut Vec<String>) {
    for manifest_path in manifests {
        let table = match read_toml(manifest_path) {
            Ok(table) => table,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let opted_in = table
            .get("lints")
            .and_then(toml::Value::as_table)
            .and_then(|lints| lints.get("workspace"))
            .and_then(toml::Value::as_bool)
            == Some(true);
        if !opted_in {
            let rel = manifest_path.strip_prefix(repo_root).unwrap_or(manifest_path);
            errors.push(format!("{} must set `[lints] workspace = true`", rel.display()));
        }

        check_gpui_dev_deps(repo_root, manifest_path, &table, errors);
    }
}

/// Whether a feature's name says it is for tests: split at each `-` and
/// `_`, its first or its last word is `test`, `tests`, or `testing`.
fn is_test_feature_name(feature: &str) -> bool {
    let mut words = feature.split(['-', '_']);
    let is_one = |word: Option<&str>| matches!(word, Some("test" | "tests" | "testing"));
    let first = words.next();
    is_one(first) || is_one(words.next_back())
}

pub(crate) fn check_test_feature_names(repo_root: &Path, manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut read = Vec::new();
    let mut seen = BTreeSet::new();
    for manifest_path in manifests {
        if let Ok(table) = read_toml(manifest_path) {
            let rel = manifest_path.strip_prefix(repo_root).unwrap_or(manifest_path);
            let key = rel.to_string_lossy().replace('\\', "/");
            seen.insert(key.clone());
            read.push((key, table));
        }
    }
    errors.extend(test_feature_errors(&read, TEST_FEATURES_STILL_NAMED_OTHERWISE));
    for root_manifest in ["Cargo.toml", "compositor/Cargo.toml"] {
        if !seen.contains(root_manifest)
            && let Ok(table) = read_toml(&repo_root.join(root_manifest))
        {
            read.push((root_manifest.to_owned(), table));
        }
    }
    errors.extend(default_test_feature_errors(&read));
}

fn non_dev_dependency_tables(manifest: &toml::Table) -> Vec<(String, &toml::Table)> {
    const SECTIONS: [&str; 2] = ["dependencies", "build-dependencies"];
    let mut tables = Vec::new();
    if let Some(ws_deps) = manifest
        .get("workspace")
        .and_then(toml::Value::as_table)
        .and_then(|ws| ws.get("dependencies"))
        .and_then(toml::Value::as_table)
    {
        tables.push(("workspace.dependencies".to_owned(), ws_deps));
    }
    for section in SECTIONS {
        if let Some(table) = manifest.get(section).and_then(toml::Value::as_table) {
            tables.push((section.to_owned(), table));
        }
    }
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for (target, table) in targets {
            let Some(target_table) = table.as_table() else {
                continue;
            };
            for section in SECTIONS {
                if let Some(deps) = target_table.get(section).and_then(toml::Value::as_table) {
                    tables.push((format!("target.{target}.{section}"), deps));
                }
            }
        }
    }
    tables
}

/// Errors for any manifest whose `[features].default` enables [`TEST_FEATURE`]
/// (directly or through another feature, on itself or on a dependency), or
/// whose non-dev dependency entry enables [`TEST_FEATURE`].
fn default_test_feature_errors(manifests: &[(String, toml::Table)]) -> Vec<String> {
    let mut errors = Vec::new();
    for (path, manifest) in manifests {
        if let Some(features) = manifest.get("features").and_then(toml::Value::as_table)
            && let Some(defaults) = features.get("default").and_then(toml::Value::as_array)
        {
            let mut visited = BTreeSet::from(["default"]);
            let mut queue: Vec<&str> = defaults.iter().filter_map(toml::Value::as_str).collect();
            let mut enabled = BTreeSet::new();
            while let Some(item) = queue.pop() {
                let turns_on_test_support =
                    item == TEST_FEATURE || item.split_once('/').is_some_and(|(_, feat)| feat == TEST_FEATURE);
                if turns_on_test_support {
                    enabled.insert(item);
                    continue;
                }
                if visited.insert(item)
                    && let Some(next) = features.get(item).and_then(toml::Value::as_array)
                {
                    queue.extend(next.iter().filter_map(toml::Value::as_str));
                }
            }
            for item in enabled {
                errors.push(format!(
                    "{path}: `[features].default` enables `{item}`: `{TEST_FEATURE}` must stay off in what ships"
                ));
            }
        }

        for (section, deps) in non_dev_dependency_tables(manifest) {
            for (dep_key, spec) in deps {
                let turns_on = spec
                    .as_table()
                    .and_then(|t| t.get("features"))
                    .and_then(toml::Value::as_array)
                    .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(TEST_FEATURE)));
                if turns_on {
                    errors.push(format!(
                        "{path}: `{section}.{dep_key}` enables `{TEST_FEATURE}`: only `[dev-dependencies]` may turn `{TEST_FEATURE}` on"
                    ));
                }
            }
        }
    }
    errors
}

/// The errors for each feature for tests a manifest declares under a name
/// other than [`TEST_FEATURE`] that `still` does not excuse, and for each
/// entry of `still` that excuses none. Each manifest is its path from the
/// repository root and what it holds.
fn test_feature_errors(manifests: &[(String, toml::Table)], still: &[(&str, &str)]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut named_otherwise = BTreeSet::new();
    for (path, manifest) in manifests {
        let features = manifest.get("features").and_then(toml::Value::as_table);
        for feature in features.into_iter().flat_map(toml::Table::keys) {
            if feature == TEST_FEATURE || !is_test_feature_name(feature) {
                continue;
            }
            named_otherwise.insert((path.as_str(), feature.as_str()));
            if !still.contains(&(path.as_str(), feature.as_str())) {
                errors.push(format!(
                    "{path}: the feature `{feature}` is named for tests: the feature that turns on what exists for tests alone is `{TEST_FEATURE}` in every crate, so name it that, or name a feature that ships for what it adds"
                ));
            }
        }
    }
    for entry in still {
        if !named_otherwise.contains(entry) {
            let (path, feature) = entry;
            errors.push(format!(
                "TEST_FEATURES_STILL_NAMED_OTHERWISE lists `{feature}` in `{path}`, but the manifest no longer declares it: remove the entry"
            ));
        }
    }
    errors
}

/// The workspace each member manifest belongs to, as the directory of the
/// manifest that holds its `[workspace.dependencies]`.
fn workspace_dir(repo_root: &Path, manifest_path: &Path) -> PathBuf {
    let compositor = repo_root.join("compositor");
    if manifest_path.starts_with(&compositor) {
        compositor
    } else {
        repo_root.to_path_buf()
    }
}

/// The crate a dependency entry names: its `package`, or its key.
fn package_name<'a>(key: &'a str, spec: &'a toml::Value) -> &'a str {
    spec.as_table()
        .and_then(|spec| spec.get("package"))
        .and_then(toml::Value::as_str)
        .unwrap_or(key)
}

fn dependency_tables(manifest: &toml::Table) -> Vec<&toml::Table> {
    const SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values().filter_map(toml::Value::as_table));
    std::iter::once(manifest)
        .chain(targets)
        .flat_map(|table| {
            SECTIONS
                .iter()
                .filter_map(|section| table.get(*section).and_then(toml::Value::as_table))
        })
        .collect()
}

/// Holds each crate from outside a workspace to one version and one set of
/// base features: a crate `[workspace.dependencies]` names is taken from
/// there by every member, and a crate two members ask for is named there.
pub(crate) fn check_workspace_dependencies(repo_root: &Path, manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut shared: BTreeMap<PathBuf, toml::Table> = BTreeMap::new();
    let mut own: BTreeMap<(PathBuf, String), BTreeSet<String>> = BTreeMap::new();
    for manifest_path in manifests {
        let Ok(manifest) = read_toml(manifest_path) else {
            continue;
        };
        let workspace = workspace_dir(repo_root, manifest_path);
        if !shared.contains_key(&workspace) {
            let table = read_toml(&workspace.join("Cargo.toml"))
                .ok()
                .and_then(|root| {
                    root.get("workspace")?
                        .as_table()?
                        .get("dependencies")?
                        .as_table()
                        .cloned()
                })
                .unwrap_or_default();
            shared.insert(workspace.clone(), table);
        }
        let rel = manifest_path
            .strip_prefix(repo_root)
            .unwrap_or(manifest_path)
            .display()
            .to_string();
        let pinned: BTreeSet<&str> = shared
            .get(&workspace)
            .into_iter()
            .flatten()
            .map(|(name, spec)| package_name(name, spec))
            .collect();
        for table in dependency_tables(&manifest) {
            for (name, spec) in table {
                if spec
                    .as_table()
                    .is_some_and(|spec| spec.contains_key("path") || spec.contains_key("workspace"))
                {
                    continue;
                }
                let package = package_name(name, spec);
                if pinned.contains(package) {
                    errors.push(format!(
                        "{rel}: `{package}` is pinned in `[workspace.dependencies]` and must be taken with `workspace = true`"
                    ));
                } else {
                    own.entry((workspace.clone(), package.to_owned()))
                        .or_default()
                        .insert(rel.clone());
                }
            }
        }
    }
    for ((_, name), manifests) in own {
        if manifests.len() > 1 {
            errors.push(format!(
                "`{name}` is declared with a version of its own in {manifests:?}: name it once in `[workspace.dependencies]`"
            ));
        }
    }
    for (workspace, table) in shared {
        for (name, spec) in &table {
            let package = package_name(name, spec);
            let no_defaults = spec
                .as_table()
                .and_then(|spec| spec.get("default-features"))
                .and_then(toml::Value::as_bool)
                == Some(false);
            if package == "gpui-pre" && !no_defaults {
                errors.push(format!(
                    "{}: `[workspace.dependencies]` `{name}` on `gpui-pre` must set `default-features = false`",
                    workspace
                        .join("Cargo.toml")
                        .strip_prefix(repo_root)
                        .unwrap_or(&workspace)
                        .display()
                ));
            }
        }
    }
}

fn check_gpui_dev_deps(repo_root: &Path, manifest_path: &Path, table: &toml::Table, errors: &mut Vec<String>) {
    if let Some(dev_deps) = table.get("dev-dependencies").and_then(toml::Value::as_table) {
        check_gpui_table(repo_root, manifest_path, dev_deps, errors);
    }
    if let Some(targets) = table.get("target").and_then(toml::Value::as_table) {
        for target_val in targets.values() {
            if let Some(dev_deps) = target_val
                .as_table()
                .and_then(|t| t.get("dev-dependencies"))
                .and_then(toml::Value::as_table)
            {
                check_gpui_table(repo_root, manifest_path, dev_deps, errors);
            }
        }
    }
}

fn check_gpui_table(repo_root: &Path, manifest_path: &Path, dev_deps: &toml::Table, errors: &mut Vec<String>) {
    for (dep_key, spec) in dev_deps {
        let Some(spec_table) = spec.as_table() else {
            if dep_key == "gpui-pre" {
                let rel = manifest_path.strip_prefix(repo_root).unwrap_or(manifest_path);
                errors.push(format!(
                    "{}: dev-dependency on `gpui-pre` must set `default-features = false`",
                    rel.display()
                ));
            }
            continue;
        };
        let pkg_name = spec_table
            .get("package")
            .and_then(toml::Value::as_str)
            .unwrap_or(dep_key.as_str());
        if pkg_name == "gpui-pre" && spec_table.get("default-features").and_then(toml::Value::as_bool) != Some(false) {
            let rel = manifest_path.strip_prefix(repo_root).unwrap_or(manifest_path);
            errors.push(format!(
                "{}: dev-dependency `{dep_key}` on `gpui-pre` must set `default-features = false`",
                rel.display()
            ));
        }
    }
}

pub(crate) fn check_single_rustfmt(repo_root: &Path, errors: &mut Vec<String>) {
    let root_rustfmt = repo_root.join("rustfmt.toml");
    if !root_rustfmt.is_file() {
        errors.push("missing root `rustfmt.toml`".to_owned());
    }

    let mut found = Vec::new();
    collect_named_files(repo_root, RUSTFMT_CONFIG_NAMES, &mut found, errors);
    for path in found {
        if path != root_rustfmt {
            let rel = path.strip_prefix(repo_root).unwrap_or(&path);
            errors.push(format!(
                "per-crate `{}` is forbidden; use root rustfmt.toml",
                rel.display()
            ));
        }
    }
}

fn collect_named_files(dir: &Path, target_names: &[&str], found: &mut Vec<PathBuf>, errors: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            errors.push(format!("failed to read directory {}: {err}", dir.display()));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                errors.push(format!("failed to inspect entry in {}: {err}", dir.display()));
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(err) => {
                errors.push(format!("failed to inspect file type {}: {err}", entry.path().display()));
                continue;
            }
        };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if file_type.is_dir() {
            if EXCLUDED_DIRS.iter().any(|&skip| name == skip) {
                continue;
            }
            collect_named_files(&entry.path(), target_names, found, errors);
        } else if file_type.is_file() && target_names.iter().any(|&target| name == target) {
            found.push(entry.path());
        }
    }
}

pub(crate) fn check_identical_clippy_configs(repo_root: &Path, errors: &mut Vec<String>) {
    let root_clippy = repo_root.join("clippy.toml");
    let compositor_clippy = repo_root.join("compositor/clippy.toml");
    match (fs::read(&root_clippy), fs::read(&compositor_clippy)) {
        (Ok(root_bytes), Ok(comp_bytes)) => {
            if root_bytes != comp_bytes {
                errors.push("`compositor/clippy.toml` must stay byte-identical to `clippy.toml`".to_owned());
            }
        }
        (Err(err), _) => errors.push(format!("failed to read `clippy.toml`: {err}")),
        (_, Err(err)) => errors.push(format!("failed to read `compositor/clippy.toml`: {err}")),
    }
}

pub(crate) fn check_root_excludes(repo_root: &Path, errors: &mut Vec<String>) {
    let table = match read_toml(&repo_root.join("Cargo.toml")) {
        Ok(table) => table,
        Err(err) => {
            errors.push(err);
            return;
        }
    };
    let excludes: Vec<&str> = table
        .get("workspace")
        .and_then(toml::Value::as_table)
        .and_then(|ws| ws.get("exclude"))
        .and_then(toml::Value::as_array)
        .map(|arr| arr.iter().filter_map(toml::Value::as_str).collect())
        .unwrap_or_default();
    if !excludes.contains(&"compositor") {
        errors.push("root Cargo.toml `workspace.exclude` must contain `compositor`".to_owned());
    }
}

pub(crate) fn check_identical_workspace_lints(repo_root: &Path, errors: &mut Vec<String>) {
    let tables = (
        read_toml(&repo_root.join("Cargo.toml")),
        read_toml(&repo_root.join("compositor/Cargo.toml")),
    );
    let (root_table, compositor_table) = match tables {
        (Ok(root_table), Ok(compositor_table)) => (root_table, compositor_table),
        (root_table, compositor_table) => {
            errors.extend(root_table.err());
            errors.extend(compositor_table.err());
            return;
        }
    };
    if !workspace_lints_match(&root_table, &compositor_table) {
        errors.push(
            "compositor/Cargo.toml `[workspace.lints]` must match root Cargo.toml `[workspace.lints]`".to_owned(),
        );
    }
}

fn workspace_lints_match(root_table: &toml::Table, compositor_table: &toml::Table) -> bool {
    let lints = |table: &toml::Table| {
        table
            .get("workspace")
            .and_then(toml::Value::as_table)
            .and_then(|ws| ws.get("lints"))
            .cloned()
    };
    let root_lints = lints(root_table);
    root_lints.is_some() && root_lints == lints(compositor_table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_lints_must_match_across_both_workspaces() {
        let root: toml::Table = toml::from_str("[workspace.lints.clippy]\ntodo = \"deny\"\n").unwrap();
        let same = root.clone();
        let drifted: toml::Table = toml::from_str("[workspace.lints.clippy]\ntodo = \"warn\"\n").unwrap();
        let none: toml::Table = toml::from_str("[workspace]\n").unwrap();
        assert!(workspace_lints_match(&root, &same));
        assert!(!workspace_lints_match(&root, &drifted));
        assert!(!workspace_lints_match(&root, &none));
        assert!(!workspace_lints_match(&none, &none));
    }

    #[test]
    fn the_feature_that_turns_test_hooks_on_has_one_name() {
        for named_for_tests in [
            "test-stop-points",
            "test_hooks",
            "test",
            "tests",
            "testing",
            "testing-hooks",
            "stop-points-test",
            "hooks_for_tests",
        ] {
            assert!(is_test_feature_name(named_for_tests), "{named_for_tests}");
        }
        for ships in [
            "gallery",
            "nested",
            "ui",
            "default",
            "images",
            "attest",
            "contest-mode",
            "latest",
            "protest-ui",
            "fastest",
            "",
        ] {
            assert!(!is_test_feature_name(ships), "{ships}");
        }

        let manifest = |text: &str| -> toml::Table { toml::from_str(text).unwrap() };
        let manifests = [
            (
                "lever/Cargo.toml".to_owned(),
                manifest("[features]\ntest-support = []\ngallery = []\n"),
            ),
            (
                "libs/crowbar-vendor-apps/Cargo.toml".to_owned(),
                manifest("[features]\ntest-stop-points = []\n[dependencies]\ntesting = \"1\"\n"),
            ),
            (
                "libs/crowbar-actions/cli/Cargo.toml".to_owned(),
                manifest(
                    "[features]\ntest-stop-points = [\"crowbar-vendor-apps/test-stop-points\"]\ntesting = []\n[dev-dependencies]\ngpui = { version = \"1\", features = [\"test-support\"] }\n",
                ),
            ),
            (
                "compositor/sys/Cargo.toml".to_owned(),
                manifest("[package]\nname = \"fulcrum-sys\"\n"),
            ),
        ];
        assert_eq!(
            test_feature_errors(&manifests[..1], &[]),
            Vec::<String>::new(),
            "the one name, and a feature that ships"
        );
        assert_eq!(
            test_feature_errors(&manifests, &[]),
            [
                "libs/crowbar-vendor-apps/Cargo.toml: the feature `test-stop-points` is named for tests: the feature that turns on what exists for tests alone is `test-support` in every crate, so name it that, or name a feature that ships for what it adds",
                "libs/crowbar-actions/cli/Cargo.toml: the feature `test-stop-points` is named for tests: the feature that turns on what exists for tests alone is `test-support` in every crate, so name it that, or name a feature that ships for what it adds",
                "libs/crowbar-actions/cli/Cargo.toml: the feature `testing` is named for tests: the feature that turns on what exists for tests alone is `test-support` in every crate, so name it that, or name a feature that ships for what it adds",
            ]
        );

        let still = [
            ("libs/crowbar-vendor-apps/Cargo.toml", "test-stop-points"),
            ("libs/crowbar-actions/cli/Cargo.toml", "test-stop-points"),
        ];
        let errors = test_feature_errors(&manifests, &still);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("libs/crowbar-actions/cli/Cargo.toml: the feature `testing`"),
            "{errors:?}"
        );
        assert_eq!(
            test_feature_errors(&manifests[..2], &still),
            [
                "TEST_FEATURES_STILL_NAMED_OTHERWISE lists `test-stop-points` in `libs/crowbar-actions/cli/Cargo.toml`, but the manifest no longer declares it: remove the entry"
            ]
        );
    }

    #[test]
    fn default_features_and_non_dev_dependencies_never_enable_test_support() {
        let manifest = |text: &str| -> toml::Table { toml::from_str(text).unwrap() };
        let clean = [
            (
                "libs/a/Cargo.toml".to_owned(),
                manifest(concat!(
                    "[features]\n",
                    "default = [\"ui\"]\n",
                    "ui = [\"dep:gpui\"]\n",
                    "test-support = [\"gpui/test-support\"]\n",
                    "[dependencies]\n",
                    "gpui = { version = \"1\", optional = true }\n",
                    "[dev-dependencies]\n",
                    "gpui = { version = \"1\", features = [\"test-support\"] }\n",
                    "[target.'cfg(unix)'.dev-dependencies]\n",
                    "other = { version = \"1\", features = [\"test-support\"] }\n",
                )),
            ),
            (
                "Cargo.toml".to_owned(),
                manifest("[workspace.dependencies]\ngpui = { version = \"1\", default-features = false }\n"),
            ),
        ];
        assert_eq!(default_test_feature_errors(&clean), Vec::<String>::new());

        let bad = [
            (
                "direct/Cargo.toml".to_owned(),
                manifest("[features]\ndefault = [\"test-support\"]\ntest-support = []\n"),
            ),
            (
                "transitive/Cargo.toml".to_owned(),
                manifest(concat!(
                    "[features]\n",
                    "default = [\"a\"]\n",
                    "a = [\"b\"]\n",
                    "b = [\"a\", \"test-support\", \"other/test-support\", \"opt?/test-support\"]\n",
                    "test-support = []\n",
                )),
            ),
            (
                "deps/Cargo.toml".to_owned(),
                manifest(concat!(
                    "[dependencies]\n",
                    "foo = { path = \"../foo\", features = [\"test-support\"] }\n",
                    "[build-dependencies]\n",
                    "bar = { path = \"../bar\", features = [\"test-support\"] }\n",
                    "[target.'cfg(unix)'.dependencies]\n",
                    "baz = { path = \"../baz\", features = [\"test-support\"] }\n",
                    "[target.'cfg(unix)'.build-dependencies]\n",
                    "qux = { path = \"../qux\", features = [\"test-support\"] }\n",
                )),
            ),
            (
                "Cargo.toml".to_owned(),
                manifest(
                    "[workspace.dependencies]\nshared = { path = \"libs/shared\", features = [\"test-support\"] }\n",
                ),
            ),
        ];
        assert_eq!(
            default_test_feature_errors(&bad),
            [
                "direct/Cargo.toml: `[features].default` enables `test-support`: `test-support` must stay off in what ships",
                "transitive/Cargo.toml: `[features].default` enables `opt?/test-support`: `test-support` must stay off in what ships",
                "transitive/Cargo.toml: `[features].default` enables `other/test-support`: `test-support` must stay off in what ships",
                "transitive/Cargo.toml: `[features].default` enables `test-support`: `test-support` must stay off in what ships",
                "deps/Cargo.toml: `dependencies.foo` enables `test-support`: only `[dev-dependencies]` may turn `test-support` on",
                "deps/Cargo.toml: `build-dependencies.bar` enables `test-support`: only `[dev-dependencies]` may turn `test-support` on",
                "deps/Cargo.toml: `target.cfg(unix).dependencies.baz` enables `test-support`: only `[dev-dependencies]` may turn `test-support` on",
                "deps/Cargo.toml: `target.cfg(unix).build-dependencies.qux` enables `test-support`: only `[dev-dependencies]` may turn `test-support` on",
                "Cargo.toml: `workspace.dependencies.shared` enables `test-support`: only `[dev-dependencies]` may turn `test-support` on",
            ]
        );
    }

    #[test]
    fn a_crate_from_outside_is_pinned_once_for_every_member_that_uses_it() {
        let root = std::env::temp_dir().join(format!("xtask-workspace-dependencies-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| -> PathBuf {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        write(
            "Cargo.toml",
            "[workspace.dependencies]\nserde = \"1\"\ngpui = { package = \"gpui-pre\", version = \"=0.3.15\" }\n",
        );
        let manifests = [
            write(
                "a/Cargo.toml",
                "[dependencies]\nserde = { workspace = true }\nb = { path = \"../b\" }\nlog = \"0.4\"\n",
            ),
            write(
                "b/Cargo.toml",
                "[dev-dependencies]\nserde = \"1\"\nanyhow = \"1\"\nui = { package = \"gpui-pre\", version = \"=0.3.15\" }\n",
            ),
            write(
                "c/Cargo.toml",
                "[target.'cfg(unix)'.dependencies]\nlogging = { package = \"log\", version = \"0.4\" }\n",
            ),
        ];
        let mut errors = Vec::new();
        check_workspace_dependencies(&root, &manifests, &mut errors);
        let _ = fs::remove_dir_all(&root);
        errors.sort();

        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(
            errors[0].contains("`[workspace.dependencies]` `gpui` on `gpui-pre` must set `default-features = false`"),
            "{errors:?}"
        );
        assert!(
            errors[1].starts_with("`log` is declared with a version of its own"),
            "{errors:?}"
        );
        assert!(
            errors[1].contains("a/Cargo.toml") && errors[1].contains("c/Cargo.toml"),
            "{errors:?}"
        );
        assert!(
            errors[2].starts_with("b/Cargo.toml: `gpui-pre` is pinned"),
            "{errors:?}"
        );
        assert!(errors[3].starts_with("b/Cargo.toml: `serde` is pinned"), "{errors:?}");
    }

    #[test]
    fn workspace_member_glob_patterns_expand_like_cargo() {
        let root = std::env::temp_dir().join(format!("xtask-workspace-members-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        };
        write("apps/alpha/Cargo.toml", "[package]\nname = \"alpha\"\n");
        write("apps/beta/Cargo.toml", "[package]\nname = \"beta\"\n");
        write("apps/skipped/Cargo.toml", "[package]\nname = \"skipped\"\n");
        write("apps/not-a-crate/README.md", "docs only\n");
        write("libs/core/Cargo.toml", "[package]\nname = \"core\"\n");
        write("libs/core/cli/Cargo.toml", "[package]\nname = \"core-cli\"\n");

        let manifest: toml::Table =
            toml::from_str("[workspace]\nmembers = [\"apps/*\", \"libs/**\"]\nexclude = [\"apps/skipped\"]\n").unwrap();
        let members = workspace_members(&root, &manifest).unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(members, ["apps/alpha", "apps/beta", "libs/core", "libs/core/cli"]);
    }
}
