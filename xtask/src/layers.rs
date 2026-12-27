// SPDX-License-Identifier: MIT
//! The crate graph of both workspaces: each crate's layer, which crate may
//! depend on which, and what the root helper and the installer bring with them.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Deserialize;

use crate::{CrateGraph, CrateNode, DepEdge, DepKind, Layer};

const UI_EXTERNAL_CRATES: &[&str] = &[
    "gpui-pre",
    "gpui-pre-platform",
    "gpui-pre-linux",
    "gpui-pre-wgpu",
    "gpui-component",
    "gpui-component-macros",
    "gpui-base",
    "gpui-kit-assets",
];

/// Every crate `crowbar-helpers`, which holds the root helper, is built
/// from, and all each may depend on outside tests. A dependency added here
/// is linked into the process that acts as root.
const ROOT_HELPER_DEPENDENCIES: &[(&str, &[&str])] = &[
    (
        "crowbar-helpers",
        &["crowbar-ipc", "crowbar-person", "libc", "serde", "serde_json"],
    ),
    ("crowbar-person", &["crowbar-ipc", "libc"]),
    ("crowbar-ipc", &["libc", "serde", "serde_json"]),
];

/// Crates from outside the workspace whose `deny.toml` `wrappers` must list
/// exactly their dependents in the root workspace. Which workspace crate may
/// depend on which is decided here, by [`validate_graph`], and nowhere else.
const DENY_WRAPPED_CRATES: &[&str] = &["gpui-pre", "ureq", "backhand", "liblzma", "ruzstd"];

const INSTALLER: &str = "crowbar-vendor-apps";
const IDENTITY: &str = "crowbar-identity";
const LEVER: &str = "crowbar-lever";
const TRANSFER: &str = "crowbar-transfer";
const TRANSFER_SERVICE: &str = "crowbar-transfer-service";
const RECORDER: &str = "crowbar-recorder";
const VENDOR_UPDATES: &str = "crowbar-vendor-updates";
const ZONE_SUGGESTIONS: &str = "crowbar-zone-suggestions";

/// The apps that install vendor apps, and so the only apps that may link
/// [`INSTALLER`].
const INSTALLING_APPS: &[&str] = &["crowbaros-lever-settings", "crowbaros-software"];
const INSTALLER_DEPENDENCIES: &[&str] = &["ureq", "backhand", "liblzma", "ruzstd"];

/// The `crowbar` command, which installs through [`INSTALLER`] and may name
/// one of [`INSTALLER_DEPENDENCIES`] for its tests alone: they pack the
/// releases they install from.
const COMMAND: &str = "crowbar-cli";

/// Every crate Cargo resolves into `crowbar-helpers` outside tests when the
/// whole workspace is built, as Base builds it: all the code the process
/// that acts as root is built from, with the features other crates turn on.
const ROOT_HELPER_CLOSURE: &[&str] = &[
    "crowbar-helpers",
    "crowbar-ipc",
    "crowbar-person",
    "equivalent",
    "foldhash",
    "hashbrown",
    "indexmap",
    "itoa",
    "libc",
    "memchr",
    "proc-macro2",
    "quote",
    "serde",
    "serde_core",
    "serde_derive",
    "serde_json",
    "syn",
    "unicode-ident",
    "zmij",
];

/// Classifies a CrowbarOS workspace crate name into its architectural [`Layer`].
pub fn classify_crate(name: &str) -> Option<Layer> {
    match name {
        "crowbar-calc" | "crowbar-fs" | "crowbar-ipc" | "crowbar-protocol" => Some(Layer::Foundation),
        "crowbar-markup"
        | "crowbar-spelling"
        | "crowbar-theme"
        | "crowbar-actions"
        | "crowbar-vendor-apps"
        | TRANSFER => Some(Layer::Domain),
        "crowbar-ui" => Some(Layer::Ui),
        "crowbaros-calc"
        | "crowbaros-editor"
        | "crowbaros-files"
        | "crowbaros-lever-settings"
        | "crowbaros-monitor"
        | "crowbaros-shell"
        | "crowbaros-software"
        | "crowbaros-studio-settings"
        | "crowbaros-theme-studio"
        | "crowbaros-transfer"
        | "crowbaros-viewer" => Some(Layer::App),
        "crowbar-cli" => Some(Layer::Command),
        "crowbar-helpers" | "crowbar-launcher" | "crowbar-notify" | "crowbar-person" | "crowbar-portal" | IDENTITY
        | RECORDER | TRANSFER_SERVICE | VENDOR_UPDATES | ZONE_SUGGESTIONS => Some(Layer::Base),
        "crowbar-lever" | "crowbar-agent" | "crowbar-remote" => Some(Layer::Lever),
        "xtask" => Some(Layer::Tooling),
        "fulcrum-codegen" => Some(Layer::CompositorCodegen),
        "fulcrum-sys" | "fulcrum-wire" => Some(Layer::CompositorLowLevel),
        "crowbar-probe" => Some(Layer::CompositorProbe),
        "crowbar-compositor" => Some(Layer::CompositorRoot),
        _ => None,
    }
}

fn edge_allowed(src_name: &str, src_layer: Layer, dep_name: &str, dep_kind: DepKind, dst_layer: Option<Layer>) -> bool {
    if src_name == "crowbar-calc" || src_name == "fulcrum-codegen" {
        return false;
    }

    let Some(dst_layer) = dst_layer else {
        return match src_name {
            "fulcrum-sys" => matches!(dep_name, "rustix" | "libc"),
            "fulcrum-wire" => dep_name == "rustix",
            _ => !UI_EXTERNAL_CRATES.contains(&dep_name) || matches!(src_layer, Layer::Ui | Layer::App),
        };
    };

    if src_name == dep_name || (dep_name == TRANSFER && src_name != TRANSFER_SERVICE) {
        return false;
    }

    match src_layer {
        Layer::Foundation => src_name == "crowbar-protocol" && dep_name == "crowbar-ipc",
        Layer::Tooling | Layer::CompositorCodegen | Layer::CompositorLowLevel => false,
        Layer::Domain => match src_name {
            "crowbar-markup" => dep_name == "crowbar-theme",
            "crowbar-spelling" | "crowbar-theme" | TRANSFER => matches!(dst_layer, Layer::Foundation),
            "crowbar-actions" => {
                matches!(dst_layer, Layer::Foundation)
                    || matches!(dep_name, "crowbar-theme" | "crowbar-spelling" | "fulcrum-wire")
            }
            "crowbar-vendor-apps" => matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-actions",
            _ => false,
        },
        Layer::Ui => matches!(dst_layer, Layer::Foundation) || matches!(dep_name, "crowbar-theme" | "crowbar-spelling"),
        Layer::App => {
            matches!(dst_layer, Layer::Foundation | Layer::Domain | Layer::Ui)
                && (dep_name != INSTALLER || INSTALLING_APPS.contains(&src_name))
        }
        Layer::Command => {
            matches!(dst_layer, Layer::Foundation | Layer::Domain)
                || (dep_name == "fulcrum-wire" && dep_kind == DepKind::Dev)
        }
        Layer::Base => match src_name {
            TRANSFER_SERVICE => matches!(dst_layer, Layer::Foundation) || dep_name == TRANSFER,
            RECORDER => matches!(dst_layer, Layer::Foundation) || dep_name == "fulcrum-wire",
            VENDOR_UPDATES | ZONE_SUGGESTIONS => {
                matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-actions"
            }
            "crowbar-person" => matches!(dst_layer, Layer::Foundation),
            "crowbar-helpers" | IDENTITY => matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-person",
            "crowbar-launcher" => {
                matches!(dst_layer, Layer::Foundation)
                    || matches!(dep_name, "crowbar-theme" | "crowbar-actions" | "crowbar-person")
            }
            "crowbar-notify" | "crowbar-portal" => {
                matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-theme"
            }
            _ => false,
        },
        Layer::Lever => match src_name {
            "crowbar-lever" => {
                matches!(dst_layer, Layer::Foundation)
                    || dep_name == "fulcrum-wire"
                    || (dep_name == "crowbar-agent" && dep_kind == DepKind::Dev)
            }
            "crowbar-agent" | "crowbar-remote" => matches!(dst_layer, Layer::Foundation),
            _ => false,
        },
        Layer::CompositorProbe => matches!(dst_layer, Layer::CompositorLowLevel),
        Layer::CompositorRoot => {
            if dep_name == "crowbar-probe" {
                dep_kind == DepKind::Dev
            } else {
                matches!(dst_layer, Layer::CompositorLowLevel)
            }
        }
    }
}

/// Validates layer classifications, dependency direction rules, and acyclicity.
pub fn validate_graph(graph: &CrateGraph) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    let mut layers = BTreeMap::new();

    for name in graph.crates.keys() {
        match classify_crate(name) {
            Some(layer) => {
                layers.insert(name.as_str(), layer);
            }
            None => errors.push(format!("unclassified workspace crate `{name}`")),
        }
    }

    for node in graph.crates.values() {
        let Some(&src_layer) = layers.get(node.name.as_str()) else {
            continue;
        };
        for dep in &node.deps {
            if takes_itself_for_its_tests(&node.name, dep) {
                continue;
            }
            let dst_layer = layers
                .get(dep.name.as_str())
                .copied()
                .or_else(|| classify_crate(&dep.name));
            if !edge_allowed(&node.name, src_layer, &dep.name, dep.kind, dst_layer) {
                let kind = match dep.kind {
                    DepKind::Normal => "normal",
                    DepKind::Dev => "dev",
                    DepKind::Build => "build",
                };
                errors.push(format!(
                    "forbidden {kind} dependency `{}` ({src_layer:?}) -> `{}`",
                    node.name, dep.name
                ));
            }
        }
    }

    for &(name, allowed) in ROOT_HELPER_DEPENDENCIES {
        let Some(node) = graph.crates.get(name) else {
            continue;
        };
        for dep in &node.deps {
            if dep.kind != DepKind::Dev && !allowed.contains(&dep.name.as_str()) {
                errors.push(format!(
                    "`{name}` is linked into the root helper and may depend only on {allowed:?}, not `{}`",
                    dep.name
                ));
            }
        }
    }

    if let Some(node) = graph.crates.get(COMMAND) {
        for dep in &node.deps {
            if dep.kind != DepKind::Dev && INSTALLER_DEPENDENCIES.contains(&dep.name.as_str()) {
                errors.push(format!(
                    "`{COMMAND}` may name `{}` under `[dev-dependencies]` alone: its tests pack the releases they install from, and the command itself installs through `{INSTALLER}`",
                    dep.name
                ));
            }
        }
    }

    check_cycles(graph, &mut errors);

    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// Whether `dep` is the crate `name` taking itself as a dev-dependency, which
/// turns a feature on for the crate's own tests and links nothing new.
fn takes_itself_for_its_tests(name: &str, dep: &DepEdge) -> bool {
    dep.kind == DepKind::Dev && dep.name == name
}

fn check_cycles(graph: &CrateGraph, errors: &mut Vec<String>) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Visiting,
        Visited,
    }

    fn dfs<'a>(
        name: &'a str,
        graph: &'a CrateGraph,
        marks: &mut HashMap<&'a str, Mark>,
        stack: &mut Vec<&'a str>,
        errors: &mut Vec<String>,
    ) {
        marks.insert(name, Mark::Visiting);
        stack.push(name);
        if let Some(node) = graph.crates.get(name) {
            for dep in &node.deps {
                let target = dep.name.as_str();
                if !graph.crates.contains_key(target) || takes_itself_for_its_tests(name, dep) {
                    continue;
                }
                match marks.get(target) {
                    Some(Mark::Visiting) => {
                        let start = stack.iter().position(|&item| item == target).unwrap_or(0);
                        let mut cycle = stack[start..].to_vec();
                        cycle.push(target);
                        errors.push(format!("dependency cycle detected: {}", cycle.join(" -> ")));
                    }
                    Some(Mark::Visited) => {}
                    None => dfs(target, graph, marks, stack, errors),
                }
            }
        }
        stack.pop();
        marks.insert(name, Mark::Visited);
    }

    let mut marks = HashMap::new();
    let mut stack = Vec::new();
    for name in graph.crates.keys() {
        if !marks.contains_key(name.as_str()) {
            dfs(name, graph, &mut marks, &mut stack, errors);
        }
    }
}

#[derive(Deserialize)]
struct RawMetadata {
    packages: Vec<RawPackage>,
    workspace_members: Vec<String>,
}

#[derive(Deserialize)]
struct RawPackage {
    id: String,
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawDependency {
    name: String,
    kind: Option<String>,
}

#[derive(Deserialize)]
struct RawResolvedMetadata {
    packages: Vec<RawResolvedPackage>,
    resolve: RawResolve,
}

#[derive(Deserialize)]
struct RawResolvedPackage {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct RawResolve {
    nodes: Vec<RawResolveNode>,
}

#[derive(Deserialize)]
struct RawResolveNode {
    id: String,
    deps: Vec<RawResolveDep>,
}

#[derive(Deserialize)]
struct RawResolveDep {
    pkg: String,
    dep_kinds: Vec<RawResolveDepKind>,
}

#[derive(Deserialize)]
struct RawResolveDepKind {
    kind: Option<String>,
}

/// What Cargo resolves: each package by its ID, with its name and the IDs
/// of the packages it links outside tests. Two versions of one crate are
/// two packages, each with what it alone links.
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedGraph {
    names: BTreeMap<String, String>,
    linked: BTreeMap<String, BTreeSet<String>>,
}

/// What Cargo resolves for the workspace at `manifest_path`: with each
/// crate's default features, as Base builds it, or with every feature of
/// every member on, as CI builds and tests it.
pub(crate) fn load_resolved_graph(manifest_path: &Path, all_features: bool) -> Result<ResolvedGraph, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let mut command = Command::new(cargo);
    command.arg("metadata").arg("--format-version").arg("1").arg("--locked");
    if all_features {
        command.arg("--all-features");
    }
    let output = command
        .arg("--manifest-path")
        .arg(manifest_path)
        .output()
        .map_err(|err| format!("failed to run cargo metadata on {}: {err}", manifest_path.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "cargo metadata failed for {}: {}",
            manifest_path.display(),
            stderr.trim()
        ));
    }
    let metadata: RawResolvedMetadata = serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("invalid cargo metadata JSON for {}: {err}", manifest_path.display()))?;
    let mut graph = ResolvedGraph {
        names: metadata.packages.into_iter().map(|pkg| (pkg.id, pkg.name)).collect(),
        linked: BTreeMap::new(),
    };
    for node in metadata.resolve.nodes {
        let linked = node
            .deps
            .into_iter()
            .filter(|dep| dep.dep_kinds.iter().any(|kind| kind.kind.as_deref() != Some("dev")))
            .map(|dep| dep.pkg)
            .collect();
        graph.linked.insert(node.id, linked);
    }
    Ok(graph)
}

/// The name of every crate Cargo resolves into the crate named `root`
/// outside tests, `root` included. The packages are followed by their IDs,
/// so a crate one version of a dependency links is not counted for a
/// program that links another version.
fn resolved_closure<'a>(resolved: &'a ResolvedGraph, root: &str) -> BTreeSet<&'a str> {
    let mut reached = BTreeSet::new();
    let mut queue: Vec<&str> = resolved
        .names
        .iter()
        .filter(|(_, name)| *name == root)
        .map(|(id, _)| id.as_str())
        .collect();
    while let Some(id) = queue.pop() {
        if !reached.insert(id) {
            continue;
        }
        if let Some(linked) = resolved.linked.get(id) {
            queue.extend(linked.iter().map(String::as_str));
        }
    }
    reached
        .into_iter()
        .filter_map(|id| resolved.names.get(id).map(String::as_str))
        .collect()
}

pub(crate) fn installer_reach_errors(resolved: &ResolvedGraph, root_members: &BTreeSet<String>) -> Vec<String> {
    let mut errors = Vec::new();
    for member in root_members {
        let closure = resolved_closure(resolved, member);
        if member == INSTALLER || closure.contains(INSTALLER) {
            continue;
        }
        for &heavy in INSTALLER_DEPENDENCIES {
            if heavy == "ureq"
                && (member == LEVER || member == TRANSFER || (member == TRANSFER_SERVICE && closure.contains(TRANSFER)))
            {
                continue;
            }
            if closure.contains(heavy) {
                let allowed = if heavy == "ureq" {
                    format!("`{INSTALLER}`, `{TRANSFER}`, or `{LEVER}`")
                } else {
                    format!("`{INSTALLER}`")
                };
                errors.push(format!(
                    "`{member}` links `{heavy}`, which may only come through {allowed}"
                ));
            }
        }
    }
    errors
}

/// Compares what Cargo resolves into `crowbar-helpers` with [`ROOT_HELPER_CLOSURE`].
pub(crate) fn root_helper_closure_errors(resolved: &ResolvedGraph) -> Vec<String> {
    let closure = resolved_closure(resolved, "crowbar-helpers");
    let expected: BTreeSet<&str> = ROOT_HELPER_CLOSURE.iter().copied().collect();
    let mut errors = Vec::new();
    for name in closure.difference(&expected) {
        errors.push(format!(
            "`{name}` is now linked into the root helper: remove it, or add it to ROOT_HELPER_CLOSURE on purpose"
        ));
    }
    for name in expected.difference(&closure) {
        errors.push(format!(
            "`{name}` is no longer linked into the root helper: remove it from ROOT_HELPER_CLOSURE"
        ));
    }
    errors
}

fn load_workspace_metadata(manifest_path: &Path) -> Result<RawMetadata, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .arg("metadata")
        .arg("--format-version")
        .arg("1")
        .arg("--no-deps")
        .arg("--manifest-path")
        .arg(manifest_path)
        .output()
        .map_err(|err| format!("failed to run cargo metadata on {}: {err}", manifest_path.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "cargo metadata failed for {}: {}",
            manifest_path.display(),
            stderr.trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("invalid cargo metadata JSON for {}: {err}", manifest_path.display()))
}

pub(crate) fn load_combined_graph(
    repo_root: &Path,
    member_manifests: &mut Vec<PathBuf>,
    root_members: &mut BTreeSet<String>,
) -> Result<CrateGraph, String> {
    let mut crates = BTreeMap::new();
    for rel in ["Cargo.toml", "compositor/Cargo.toml"] {
        let metadata = load_workspace_metadata(&repo_root.join(rel))?;
        let members: BTreeSet<&str> = metadata.workspace_members.iter().map(String::as_str).collect();
        for pkg in metadata.packages {
            if !members.contains(pkg.id.as_str()) {
                continue;
            }
            member_manifests.push(pkg.manifest_path);
            if rel == "Cargo.toml" {
                root_members.insert(pkg.name.clone());
            }
            let deps = pkg
                .dependencies
                .into_iter()
                .map(|dep| DepEdge {
                    name: dep.name,
                    kind: match dep.kind.as_deref() {
                        Some("dev") => DepKind::Dev,
                        Some("build") => DepKind::Build,
                        _ => DepKind::Normal,
                    },
                })
                .collect();
            if crates
                .insert(pkg.name.clone(), CrateNode { name: pkg.name, deps })
                .is_some()
            {
                return Err(format!("duplicate workspace package across root and compositor: {rel}"));
            }
        }
    }
    Ok(CrateGraph { crates })
}

/// Compares each `deny.toml` `wrappers` list for [`DENY_WRAPPED_CRATES`] with
/// the root workspace crates that depend on that crate. [`validate_graph`]
/// decides which of those edges the layering allows, so `deny.toml` holds no
/// layering policy of its own.
pub(crate) fn deny_wrapper_errors(
    deny: &toml::Table,
    graph: &CrateGraph,
    root_members: &BTreeSet<String>,
) -> Vec<String> {
    let bans: Vec<&toml::Table> = deny
        .get("bans")
        .and_then(toml::Value::as_table)
        .and_then(|bans| bans.get("deny"))
        .and_then(toml::Value::as_array)
        .map_or_default(|entries| entries.iter().filter_map(toml::Value::as_table).collect());

    let mut errors = Vec::new();
    for &wrapped in DENY_WRAPPED_CRATES {
        let Some(ban) = bans
            .iter()
            .find(|ban| ban.get("crate").and_then(toml::Value::as_str) == Some(wrapped))
        else {
            errors.push(format!(
                "deny.toml `[bans] deny` must restrict `{wrapped}` with `wrappers`"
            ));
            continue;
        };
        let listed: BTreeSet<&str> = ban
            .get("wrappers")
            .and_then(toml::Value::as_array)
            .map_or_default(|wrappers| wrappers.iter().filter_map(toml::Value::as_str).collect());
        let listed_members: BTreeSet<&str> = listed
            .iter()
            .copied()
            .filter(|name| root_members.contains(*name))
            .collect();
        let dependents: BTreeSet<&str> = root_members
            .iter()
            .map(String::as_str)
            .filter(|&member| {
                graph
                    .crates
                    .get(member)
                    .is_some_and(|node| node.deps.iter().any(|dep| dep.name == wrapped))
            })
            .collect();
        if listed_members != dependents {
            errors.push(format!(
                "deny.toml `wrappers` for `{wrapped}` lists workspace crates {listed_members:?}, but its dependents are {dependents:?}"
            ));
        }
        for name in listed.difference(&listed_members) {
            if classify_crate(name).is_some() {
                errors.push(format!(
                    "deny.toml `wrappers` for `{wrapped}` names `{name}`, which is not a root workspace crate"
                ));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{manifests::read_toml, repo_root};

    fn valid_baseline_graph() -> CrateGraph {
        let crates = [
            ("crowbar-calc", vec![]),
            ("crowbar-fs", vec![("libc", DepKind::Normal)]),
            ("crowbar-ipc", vec![("serde", DepKind::Normal)]),
            (
                "crowbar-protocol",
                vec![("crowbar-ipc", DepKind::Normal), ("serde", DepKind::Normal)],
            ),
            ("crowbar-markup", vec![("crowbar-theme", DepKind::Normal)]),
            ("crowbar-spelling", vec![]),
            (
                TRANSFER,
                vec![
                    ("crowbar-protocol", DepKind::Normal),
                    ("crowbar-fs", DepKind::Normal),
                    ("ureq", DepKind::Normal),
                ],
            ),
            (
                TRANSFER_SERVICE,
                vec![
                    ("crowbar-ipc", DepKind::Normal),
                    ("crowbar-protocol", DepKind::Normal),
                    (TRANSFER, DepKind::Normal),
                ],
            ),
            ("crowbar-theme", vec![("crowbar-fs", DepKind::Normal)]),
            (
                "crowbar-actions",
                vec![
                    ("crowbar-fs", DepKind::Normal),
                    ("crowbar-ipc", DepKind::Normal),
                    ("crowbar-protocol", DepKind::Normal),
                    ("crowbar-spelling", DepKind::Normal),
                    ("crowbar-theme", DepKind::Normal),
                    ("fulcrum-wire", DepKind::Normal),
                ],
            ),
            (
                "crowbar-vendor-apps",
                vec![
                    ("crowbar-actions", DepKind::Normal),
                    ("crowbar-ipc", DepKind::Normal),
                    ("ureq", DepKind::Normal),
                ],
            ),
            (
                "crowbar-cli",
                vec![
                    ("crowbar-actions", DepKind::Normal),
                    ("crowbar-ipc", DepKind::Normal),
                    ("crowbar-vendor-apps", DepKind::Normal),
                    ("fulcrum-wire", DepKind::Dev),
                ],
            ),
            (
                "crowbar-ui",
                vec![
                    ("crowbar-theme", DepKind::Normal),
                    ("crowbar-spelling", DepKind::Normal),
                    ("gpui-pre", DepKind::Normal),
                    ("gpui-pre", DepKind::Dev),
                ],
            ),
            (
                "crowbaros-calc",
                vec![
                    ("crowbar-calc", DepKind::Normal),
                    ("crowbar-ui", DepKind::Normal),
                    ("gpui-pre", DepKind::Normal),
                ],
            ),
            (
                "crowbaros-editor",
                vec![
                    ("crowbar-fs", DepKind::Normal),
                    ("crowbar-ui", DepKind::Normal),
                    ("gpui-pre", DepKind::Normal),
                ],
            ),
            (
                "crowbaros-software",
                vec![
                    ("crowbar-actions", DepKind::Normal),
                    ("crowbar-vendor-apps", DepKind::Normal),
                    ("crowbar-ui", DepKind::Normal),
                    ("gpui-pre", DepKind::Normal),
                ],
            ),
            (
                "crowbar-person",
                vec![("crowbar-ipc", DepKind::Normal), ("libc", DepKind::Normal)],
            ),
            (
                "crowbar-helpers",
                vec![("crowbar-ipc", DepKind::Normal), ("crowbar-person", DepKind::Normal)],
            ),
            (
                "crowbar-launcher",
                vec![
                    ("crowbar-fs", DepKind::Normal),
                    ("crowbar-ipc", DepKind::Normal),
                    ("crowbar-protocol", DepKind::Normal),
                    ("crowbar-theme", DepKind::Normal),
                    ("crowbar-actions", DepKind::Normal),
                    ("crowbar-person", DepKind::Normal),
                ],
            ),
            (
                "crowbar-notify",
                vec![("crowbar-ipc", DepKind::Normal), ("crowbar-protocol", DepKind::Normal)],
            ),
            ("crowbar-portal", vec![("crowbar-theme", DepKind::Normal)]),
            (
                "crowbar-lever",
                vec![
                    ("crowbar-fs", DepKind::Normal),
                    ("crowbar-ipc", DepKind::Normal),
                    ("crowbar-protocol", DepKind::Normal),
                    ("fulcrum-wire", DepKind::Normal),
                ],
            ),
            (
                "crowbar-agent",
                vec![("crowbar-ipc", DepKind::Normal), ("crowbar-protocol", DepKind::Normal)],
            ),
            (
                "crowbar-remote",
                vec![("crowbar-fs", DepKind::Normal), ("crowbar-protocol", DepKind::Normal)],
            ),
            ("xtask", vec![("serde_json", DepKind::Normal)]),
            ("fulcrum-codegen", vec![]),
            (
                "fulcrum-sys",
                vec![("rustix", DepKind::Normal), ("libc", DepKind::Normal)],
            ),
            ("fulcrum-wire", vec![("rustix", DepKind::Normal)]),
            (
                "crowbar-probe",
                vec![("fulcrum-sys", DepKind::Normal), ("fulcrum-wire", DepKind::Normal)],
            ),
            (
                "crowbar-compositor",
                vec![
                    ("fulcrum-sys", DepKind::Normal),
                    ("fulcrum-wire", DepKind::Normal),
                    ("crowbar-probe", DepKind::Dev),
                ],
            ),
        ]
        .into_iter()
        .map(|(name, deps)| {
            (
                name.to_owned(),
                CrateNode {
                    name: name.to_owned(),
                    deps: deps
                        .into_iter()
                        .map(|(dep_name, kind)| DepEdge {
                            name: dep_name.to_owned(),
                            kind,
                        })
                        .collect(),
                },
            )
        })
        .collect();
        CrateGraph { crates }
    }

    fn assert_edge_rejected(src: &str, dst: &str, kind: DepKind) {
        let mut graph = valid_baseline_graph();
        graph.crates.get_mut(src).unwrap().deps.push(DepEdge {
            name: dst.to_owned(),
            kind,
        });
        let err = validate_graph(&graph)
            .err()
            .unwrap_or_else(|| panic!("expected forbidden edge error for {src} -> {dst}"));
        assert!(
            err.iter().any(|msg| msg.contains(src) && msg.contains(dst)),
            "expected error mentioning {src} -> {dst}, got: {err:?}"
        );
    }

    #[test]
    fn valid_graph_passes() {
        validate_graph(&valid_baseline_graph()).unwrap();
    }

    #[test]
    fn rejects_forbidden_layer_edges() {
        assert_edge_rejected("crowbar-fs", "crowbaros-calc", DepKind::Normal);
        assert_edge_rejected("crowbar-fs", "crowbar-ipc", DepKind::Normal);
        assert_edge_rejected("crowbar-protocol", "crowbar-fs", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "crowbar-ui", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "crowbar-actions", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "crowbar-theme", DepKind::Normal);
        assert_edge_rejected("crowbar-launcher", "crowbar-ui", DepKind::Normal);
        assert_edge_rejected("crowbar-person", "crowbar-actions", DepKind::Normal);
        assert_edge_rejected("crowbar-notify", "crowbar-person", DepKind::Normal);
        assert_edge_rejected("crowbaros-calc", "crowbar-person", DepKind::Normal);
        assert_edge_rejected("crowbar-lever", "crowbar-actions", DepKind::Normal);
        assert_edge_rejected("crowbar-agent", "crowbar-lever", DepKind::Normal);
        assert_edge_rejected("crowbar-remote", "crowbar-lever", DepKind::Normal);
        assert_edge_rejected("crowbar-lever", "crowbar-remote", DepKind::Normal);
        assert_edge_rejected("crowbar-remote", "crowbar-actions", DepKind::Normal);
        assert_edge_rejected("crowbaros-calc", "crowbaros-editor", DepKind::Normal);
        assert_edge_rejected("crowbar-markup", "gpui-pre", DepKind::Normal);
        assert_edge_rejected("crowbar-markup", "crowbar-ui", DepKind::Normal);
        assert_edge_rejected("crowbar-spelling", "gpui-pre", DepKind::Normal);
        assert_edge_rejected("crowbar-spelling", "crowbar-actions", DepKind::Normal);
        assert_edge_rejected("crowbar-theme", "gpui-pre", DepKind::Normal);
        assert_edge_rejected("crowbar-theme", "gpui-pre", DepKind::Dev);
        assert_edge_rejected("fulcrum-wire", "gpui-pre", DepKind::Normal);
        assert_edge_rejected("fulcrum-sys", "fulcrum-wire", DepKind::Normal);
        assert_edge_rejected("fulcrum-codegen", "rustix", DepKind::Normal);
        assert_edge_rejected("crowbar-compositor", "crowbar-probe", DepKind::Normal);
        assert_edge_rejected("crowbar-calc", "libc", DepKind::Normal);
        assert_edge_rejected("crowbar-notify", "xtask", DepKind::Normal);
    }

    #[test]
    fn only_apps_and_the_crowbar_command_link_the_vendor_app_engine() {
        assert_edge_rejected("crowbar-actions", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-launcher", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-lever", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-theme", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-ui", "crowbar-actions", DepKind::Normal);
        assert_edge_rejected("crowbar-ui", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-vendor-apps", "crowbar-theme", DepKind::Normal);
        assert_edge_rejected("crowbar-vendor-apps", "fulcrum-wire", DepKind::Normal);
        assert_edge_rejected("crowbar-vendor-apps", "crowbar-cli", DepKind::Normal);
    }

    #[test]
    fn only_the_apps_that_install_link_the_installer() {
        let links_installer =
            |app: &str| edge_allowed(app, Layer::App, INSTALLER, DepKind::Normal, classify_crate(INSTALLER));
        for app in [
            "crowbaros-calc",
            "crowbaros-editor",
            "crowbaros-files",
            "crowbaros-monitor",
            "crowbaros-shell",
            "crowbaros-studio-settings",
            "crowbaros-theme-studio",
            "crowbaros-transfer",
            "crowbaros-viewer",
        ] {
            assert_eq!(classify_crate(app), Some(Layer::App), "{app}");
            assert!(!links_installer(app), "{app} may not link the installer");
        }
        for &app in INSTALLING_APPS {
            assert_eq!(classify_crate(app), Some(Layer::App), "{app}");
            assert!(links_installer(app), "{app} installs vendor apps");
        }
        assert_edge_rejected("crowbaros-calc", INSTALLER, DepKind::Normal);
    }

    #[test]
    fn levers_tests_may_drive_the_terminal_clients_library_and_lever_itself_may_not_link_it() {
        let with = |kind: DepKind| {
            let mut graph = valid_baseline_graph();
            graph.crates.get_mut("crowbar-lever").unwrap().deps.push(DepEdge {
                name: "crowbar-agent".to_owned(),
                kind,
            });
            validate_graph(&graph)
        };
        with(DepKind::Dev).unwrap();
        for (kind, named) in [(DepKind::Normal, "normal"), (DepKind::Build, "build")] {
            assert_eq!(
                with(kind).unwrap_err(),
                [format!(
                    "forbidden {named} dependency `crowbar-lever` (Lever) -> `crowbar-agent`"
                )]
            );
        }
        assert_edge_rejected("crowbar-agent", "crowbar-lever", DepKind::Dev);
    }

    #[test]
    fn only_the_transfer_service_links_the_localsend_engine() {
        assert_edge_rejected("crowbar-actions", TRANSFER, DepKind::Normal);
        assert_edge_rejected("crowbaros-editor", TRANSFER, DepKind::Normal);
        assert_edge_rejected(COMMAND, TRANSFER, DepKind::Normal);
        assert_edge_rejected("crowbar-launcher", TRANSFER, DepKind::Normal);
        assert_edge_rejected(TRANSFER_SERVICE, INSTALLER, DepKind::Normal);
        assert_edge_rejected(TRANSFER, "crowbar-actions", DepKind::Normal);
        let members = [TRANSFER, TRANSFER_SERVICE, "crowbar-actions"]
            .map(str::to_owned)
            .into_iter()
            .collect();
        let mut graph = resolved(&[
            (TRANSFER, &["ureq"]),
            (TRANSFER_SERVICE, &[TRANSFER]),
            ("crowbar-actions", &["serde"]),
        ]);
        assert!(installer_reach_errors(&graph, &members).is_empty());
        link(&mut graph, TRANSFER, "ruzstd");
        link(&mut graph, "serde", "ureq");
        let errors = installer_reach_errors(&graph, &members);
        assert_eq!(errors.len(), 3);
        assert!(errors.iter().any(|e| e.contains("`crowbar-actions` links `ureq`")));
    }

    #[test]
    fn the_crowbar_command_is_a_leaf_with_no_ui() {
        assert_edge_rejected("crowbar-cli", "crowbar-ui", DepKind::Normal);
        assert_edge_rejected("crowbar-cli", "gpui-pre", DepKind::Normal);
        assert_edge_rejected("crowbar-cli", "fulcrum-wire", DepKind::Normal);
        assert_edge_rejected("crowbar-cli", "crowbar-person", DepKind::Normal);
        assert_edge_rejected("crowbaros-software", "crowbar-cli", DepKind::Normal);
        assert_edge_rejected("crowbar-launcher", "crowbar-cli", DepKind::Normal);
    }

    #[test]
    fn the_crowbar_command_names_the_installers_crates_for_its_tests_alone() {
        let with = |kind: DepKind| {
            let mut graph = valid_baseline_graph();
            let command = graph.crates.get_mut(COMMAND).unwrap();
            for &name in INSTALLER_DEPENDENCIES {
                command.deps.push(DepEdge {
                    name: name.to_owned(),
                    kind,
                });
            }
            validate_graph(&graph)
        };
        with(DepKind::Dev).unwrap();
        for kind in [DepKind::Normal, DepKind::Build] {
            let errors = with(kind).unwrap_err();
            assert_eq!(errors.len(), INSTALLER_DEPENDENCIES.len(), "{errors:?}");
            for (error, name) in errors.iter().zip(INSTALLER_DEPENDENCIES) {
                assert!(
                    error.starts_with(&format!(
                        "`crowbar-cli` may name `{name}` under `[dev-dependencies]` alone"
                    )),
                    "{errors:?}"
                );
            }
        }
    }

    #[test]
    fn the_root_helper_links_nothing_outside_its_list() {
        assert_edge_rejected("crowbar-helpers", "image", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "ureq", DepKind::Build);
        assert_edge_rejected("crowbar-person", "serde", DepKind::Normal);
        assert_edge_rejected("crowbar-ipc", "crowbar-fs", DepKind::Normal);
        assert_edge_rejected("crowbar-ipc", "rustix", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "crowbar-protocol", DepKind::Normal);
        assert_edge_rejected("crowbar-person", "crowbar-protocol", DepKind::Normal);
        assert_edge_rejected("crowbar-person", "crowbar-fs", DepKind::Normal);
        assert_edge_rejected("crowbar-person", "serde_json", DepKind::Normal);
        assert_edge_rejected("crowbar-ipc", "crowbar-protocol", DepKind::Normal);

        let mut graph = valid_baseline_graph();
        graph.crates.get_mut("crowbar-helpers").unwrap().deps.push(DepEdge {
            name: "tempfile".to_owned(),
            kind: DepKind::Dev,
        });
        validate_graph(&graph).unwrap();
    }

    fn link(graph: &mut ResolvedGraph, id: &str, linked: &str) {
        for id in [id, linked] {
            let name = id.split(' ').next().unwrap_or(id);
            graph.names.insert(id.to_owned(), name.to_owned());
        }
        graph.linked.entry(id.to_owned()).or_default().insert(linked.to_owned());
    }

    /// A resolved graph from each package's ID and the IDs it links, where
    /// an ID is the crate's name, or its name, a space, and its version.
    fn resolved(edges: &[(&str, &[&str])]) -> ResolvedGraph {
        let mut graph = ResolvedGraph::default();
        for &(id, linked) in edges {
            for dep in linked {
                link(&mut graph, id, dep);
            }
        }
        graph
    }

    #[test]
    fn the_root_helpers_resolved_crates_must_be_the_listed_ones() {
        let through_serde_json: Vec<&str> = ROOT_HELPER_CLOSURE
            .iter()
            .copied()
            .filter(|&name| !matches!(name, "crowbar-helpers" | "serde_json"))
            .collect();
        let listed = resolved(&[
            ("crowbar-helpers", &["serde_json"]),
            ("serde_json", &through_serde_json),
            ("crowbar-vendor-apps", &["ureq"]),
        ]);
        assert_eq!(root_helper_closure_errors(&listed), Vec::<String>::new());

        let mut grown = listed.clone();
        link(&mut grown, "serde_json", "ureq");
        let errors = root_helper_closure_errors(&grown);
        assert!(
            errors.iter().any(|msg| msg.contains("`ureq` is now linked")),
            "{errors:?}"
        );

        let mut shrunk = listed;
        shrunk.linked.get_mut("serde_json").unwrap().remove("indexmap");
        let errors = root_helper_closure_errors(&shrunk);
        assert!(
            errors.iter().any(|msg| msg.contains("`indexmap` is no longer linked")),
            "{errors:?}"
        );
    }

    #[test]
    fn a_crate_only_another_version_of_a_dependency_links_is_not_in_the_root_helper() {
        let through_serde_json: Vec<&str> = ROOT_HELPER_CLOSURE
            .iter()
            .copied()
            .filter(|&name| !matches!(name, "crowbar-helpers" | "serde_json"))
            .collect();
        let mut two_versions = resolved(&[
            ("crowbar-helpers", &["serde_json"]),
            ("serde_json", &through_serde_json),
            ("indexmap", &["hashbrown", "equivalent"]),
            ("hashbrown", &["foldhash"]),
            (
                "crowbaros-viewer",
                &["indexmap 1.9.3", "hashbrown 0.16.1", "serde_json"],
            ),
            ("indexmap 1.9.3", &["autocfg", "hashbrown 0.12.3"]),
            ("hashbrown 0.16.1", &["allocator-api2", "foldhash"]),
        ]);
        assert_eq!(root_helper_closure_errors(&two_versions), Vec::<String>::new());
        let viewer = resolved_closure(&two_versions, "crowbaros-viewer");
        assert!(
            viewer.contains("autocfg") && viewer.contains("allocator-api2"),
            "{viewer:?}"
        );
        let both: Vec<&str> = resolved_closure(&two_versions, "indexmap").into_iter().collect();
        assert_eq!(both, ["autocfg", "equivalent", "foldhash", "hashbrown", "indexmap"]);

        link(&mut two_versions, "serde_json", "indexmap 1.9.3");
        assert_eq!(
            root_helper_closure_errors(&two_versions),
            ["`autocfg` is now linked into the root helper: remove it, or add it to ROOT_HELPER_CLOSURE on purpose"]
        );
    }

    #[test]
    fn the_installers_crates_reach_a_program_only_through_the_installer() {
        let members: BTreeSet<String> = [
            "crowbar-actions",
            "crowbar-vendor-apps",
            "crowbaros-software",
            "crowbar-launcher",
        ]
        .iter()
        .map(|&name| name.to_owned())
        .collect();
        let clean = resolved(&[
            ("crowbar-vendor-apps", &["crowbar-actions", "ureq", "backhand"]),
            ("backhand", &["liblzma"]),
            ("crowbaros-software", &["crowbar-actions", "crowbar-vendor-apps"]),
            ("crowbar-launcher", &["crowbar-actions"]),
            ("crowbar-actions", &["serde"]),
        ]);
        assert_eq!(installer_reach_errors(&clean, &members), Vec::<String>::new());

        let mut leaked = clean;
        link(&mut leaked, "crowbar-actions", "ruzstd");
        let errors = installer_reach_errors(&leaked, &members);
        assert!(
            errors
                .iter()
                .any(|msg| msg.contains("`crowbar-launcher` links `ruzstd`")),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .any(|msg| msg.contains("`crowbar-actions` links `ruzstd`")),
            "{errors:?}"
        );
        assert!(
            !errors.iter().any(|msg| msg.contains("`crowbaros-software`")),
            "{errors:?}"
        );
    }

    #[test]
    fn a_crate_may_take_itself_for_its_own_tests_and_in_no_other_way() {
        for kind in [DepKind::Dev, DepKind::Normal, DepKind::Build] {
            let mut graph = valid_baseline_graph();
            graph.crates.get_mut("crowbar-lever").unwrap().deps.push(DepEdge {
                name: "crowbar-lever".to_owned(),
                kind,
            });
            assert_eq!(validate_graph(&graph).is_ok(), kind == DepKind::Dev, "{kind:?}");
        }
    }

    #[test]
    fn rejects_dependency_cycles() {
        let mut graph = valid_baseline_graph();
        graph.crates.get_mut("crowbar-fs").unwrap().deps.push(DepEdge {
            name: "crowbar-theme".to_owned(),
            kind: DepKind::Normal,
        });
        let err = validate_graph(&graph).unwrap_err();
        assert!(err.iter().any(|msg| msg.contains("dependency cycle detected")));
    }

    fn root_members(graph: &CrateGraph) -> BTreeSet<String> {
        graph
            .crates
            .keys()
            .filter(|name| {
                !name.starts_with("fulcrum-") && !matches!(name.as_str(), "crowbar-probe" | "crowbar-compositor")
            })
            .cloned()
            .collect()
    }

    fn deny_with_wrappers(wrapped: &str, wrappers: &[&str]) -> toml::Table {
        let mut deny = read_toml(&repo_root().unwrap().join("deny.toml")).unwrap();
        let entries = deny["bans"]["deny"].as_array_mut().unwrap();
        let ban = entries
            .iter_mut()
            .find(|ban| ban.get("crate").and_then(toml::Value::as_str) == Some(wrapped))
            .unwrap()
            .as_table_mut()
            .unwrap();
        ban.insert(
            "wrappers".to_owned(),
            toml::Value::Array(
                wrappers
                    .iter()
                    .map(|&name| toml::Value::String(name.to_owned()))
                    .collect(),
            ),
        );
        deny
    }

    #[test]
    fn deny_wrappers_must_match_the_layering() {
        let graph = valid_baseline_graph();
        let members = root_members(&graph);
        let exact = deny_with_wrappers("ureq", &[INSTALLER, TRANSFER]);
        let errors = deny_wrapper_errors(&exact, &graph, &members);
        assert!(!errors.iter().any(|msg| msg.contains("`ureq`")), "{errors:?}");

        let too_wide = deny_with_wrappers("ureq", &[INSTALLER, TRANSFER, "crowbar-notify"]);
        let errors = deny_wrapper_errors(&too_wide, &graph, &members);
        assert!(errors.iter().any(|msg| msg.contains("`ureq`")), "{errors:?}");

        let too_narrow = deny_with_wrappers("ureq", &[INSTALLER]);
        let errors = deny_wrapper_errors(&too_narrow, &graph, &members);
        assert!(errors.iter().any(|msg| msg.contains("`ureq`")), "{errors:?}");

        let mut missing = too_narrow;
        missing["bans"]["deny"]
            .as_array_mut()
            .unwrap()
            .retain(|ban| ban.get("crate").and_then(toml::Value::as_str) != Some("backhand"));
        let errors = deny_wrapper_errors(&missing, &graph, &members);
        assert!(
            errors.iter().any(|msg| msg.contains("must restrict `backhand`")),
            "{errors:?}"
        );
    }

    #[test]
    fn a_non_ui_crate_may_not_use_the_component_macros() {
        assert_edge_rejected("crowbar-theme", "gpui-component-macros", DepKind::Normal);
    }

    #[test]
    fn rejects_unclassified_crate() {
        let mut graph = valid_baseline_graph();
        graph.crates.insert(
            "rogue-crate".to_owned(),
            CrateNode {
                name: "rogue-crate".to_owned(),
                deps: vec![],
            },
        );
        let err = validate_graph(&graph).unwrap_err();
        assert!(
            err.iter()
                .any(|msg| msg.contains("unclassified workspace crate `rogue-crate`"))
        );
    }
}
