// SPDX-License-Identifier: MIT
//! Workspace layering and hygiene verification across both CrowbarOS Cargo workspaces.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Deserialize;

/// Logical architectural layer of a crate in CrowbarOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    Foundation,
    Domain,
    Ui,
    App,
    Command,
    Base,
    Lever,
    Tooling,
    CompositorCodegen,
    CompositorLowLevel,
    CompositorProbe,
    CompositorRoot,
}

/// Cargo dependency kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepKind {
    Normal,
    Dev,
    Build,
}

/// Directed edge from one workspace crate to a declared dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepEdge {
    pub name: String,
    pub kind: DepKind,
}

/// A workspace crate and its declared dependencies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateNode {
    pub name: String,
    pub deps: Vec<DepEdge>,
}

/// Combined workspace crate graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateGraph {
    pub crates: BTreeMap<String, CrateNode>,
}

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

const EXCLUDED_DIRS: &[&str] = &[".git", "target", ".lab", "gpui-source"];

const RUSTFMT_CONFIG_NAMES: &[&str] = &["rustfmt.toml", ".rustfmt.toml"];

/// Every crate `crowbar-helpers`, which holds the root helper, is built
/// from, and all each may depend on outside tests. A dependency added here
/// is linked into the process that acts as root.
const ROOT_HELPER_DEPENDENCIES: &[(&str, &[&str])] = &[
    (
        "crowbar-helpers",
        &["crowbar-ipc", "crowbar-person", "libc", "serde", "serde_json"],
    ),
    ("crowbar-person", &["libc"]),
    ("crowbar-ipc", &["libc", "serde", "serde_json"]),
];

/// Crates whose `deny.toml` `wrappers` must list exactly their dependents in the root workspace.
const DENY_WRAPPED_CRATES: &[&str] = &[
    "gpui-pre",
    "crowbar-ui",
    "crowbar-actions",
    "crowbar-vendor-apps",
    "fulcrum-wire",
    "ureq",
    "backhand",
    "liblzma",
    "ruzstd",
];

/// The vendor-app installer and the HTTP and archive crates it alone may
/// bring: a workspace crate that resolves any of the latter must have got
/// it through the installer.
const INSTALLER: &str = "crowbar-vendor-apps";
const INSTALLER_ONLY_CRATES: &[&str] = &["ureq", "backhand", "liblzma", "ruzstd"];

/// Every crate Cargo resolves into `crowbar-helpers` outside tests when the
/// whole workspace is built, as Base builds it: all the code the process
/// that acts as root is built from, with the features other crates turn on.
const ROOT_HELPER_CLOSURE: &[&str] = &[
    "allocator-api2",
    "autocfg",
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

/// Resolves the repository root from the `xtask` manifest directory.
pub fn repo_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf)
}

/// Classifies a CrowbarOS workspace crate name into its architectural [`Layer`].
pub fn classify_crate(name: &str) -> Option<Layer> {
    match name {
        "crowbar-calc" | "crowbar-fs" | "crowbar-ipc" | "crowbar-protocol" => Some(Layer::Foundation),
        "crowbar-theme" | "crowbar-actions" | "crowbar-vendor-apps" => Some(Layer::Domain),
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
        | "crowbaros-viewer" => Some(Layer::App),
        "crowbar-cli" => Some(Layer::Command),
        "crowbar-helpers" | "crowbar-launcher" | "crowbar-notify" | "crowbar-person" | "crowbar-portal" => {
            Some(Layer::Base)
        }
        "crowbar-lever" | "crowbar-agent" => Some(Layer::Lever),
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

    if src_name == dep_name {
        return false;
    }

    match src_layer {
        Layer::Foundation => src_name == "crowbar-protocol" && dep_name == "crowbar-ipc",
        Layer::Tooling | Layer::CompositorCodegen | Layer::CompositorLowLevel => false,
        Layer::Domain => match src_name {
            "crowbar-theme" => matches!(dst_layer, Layer::Foundation),
            "crowbar-actions" => {
                matches!(dst_layer, Layer::Foundation) || matches!(dep_name, "crowbar-theme" | "fulcrum-wire")
            }
            "crowbar-vendor-apps" => matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-actions",
            _ => false,
        },
        Layer::Ui => matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-theme",
        Layer::App => matches!(dst_layer, Layer::Foundation | Layer::Domain | Layer::Ui),
        Layer::Command => {
            matches!(dst_layer, Layer::Foundation | Layer::Domain)
                || (dep_name == "fulcrum-wire" && dep_kind == DepKind::Dev)
        }
        Layer::Base => match src_name {
            "crowbar-person" => matches!(dst_layer, Layer::Foundation),
            "crowbar-helpers" => matches!(dst_layer, Layer::Foundation) || dep_name == "crowbar-person",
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
            "crowbar-lever" => matches!(dst_layer, Layer::Foundation) || dep_name == "fulcrum-wire",
            "crowbar-agent" => matches!(dst_layer, Layer::Foundation),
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

    check_cycles(graph, &mut errors);

    if errors.is_empty() { Ok(()) } else { Err(errors) }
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
                if !graph.crates.contains_key(target) {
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

/// Runs all workspace layering and repository hygiene checks against `repo_root`.
pub fn check_repo(repo_root: &Path) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    let mut member_manifests = Vec::new();
    let mut root_members = BTreeSet::new();

    match load_combined_graph(repo_root, &mut member_manifests, &mut root_members) {
        Ok(graph) => {
            if let Err(mut graph_errors) = validate_graph(&graph) {
                errors.append(&mut graph_errors);
            }
            match read_toml(&repo_root.join("deny.toml")) {
                Ok(deny) => errors.extend(deny_wrapper_errors(&deny, &graph, &root_members)),
                Err(err) => errors.push(err),
            }
        }
        Err(err) => errors.push(err),
    }

    match load_resolved_graph(&repo_root.join("Cargo.toml")) {
        Ok(resolved) => {
            errors.extend(root_helper_closure_errors(&resolved));
            errors.extend(installer_reach_errors(&resolved, &root_members));
        }
        Err(err) => errors.push(err),
    }

    check_member_manifests(repo_root, &member_manifests, &mut errors);
    check_single_rustfmt(repo_root, &mut errors);
    check_identical_clippy_configs(repo_root, &mut errors);
    check_root_excludes(repo_root, &mut errors);
    check_identical_workspace_lints(repo_root, &mut errors);

    if errors.is_empty() { Ok(()) } else { Err(errors) }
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

/// Each resolved crate's name and the names of what it links outside tests.
type ResolvedGraph = BTreeMap<String, BTreeSet<String>>;

fn load_resolved_graph(manifest_path: &Path) -> Result<ResolvedGraph, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .arg("metadata")
        .arg("--format-version")
        .arg("1")
        .arg("--locked")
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
    let names: HashMap<&str, &str> = metadata
        .packages
        .iter()
        .map(|pkg| (pkg.id.as_str(), pkg.name.as_str()))
        .collect();
    let mut graph = ResolvedGraph::new();
    for node in &metadata.resolve.nodes {
        let Some(&name) = names.get(node.id.as_str()) else {
            continue;
        };
        let linked = graph.entry(name.to_owned()).or_default();
        for dep in &node.deps {
            let outside_tests = dep.dep_kinds.iter().any(|kind| kind.kind.as_deref() != Some("dev"));
            if let (true, Some(&dep_name)) = (outside_tests, names.get(dep.pkg.as_str())) {
                linked.insert(dep_name.to_owned());
            }
        }
    }
    Ok(graph)
}

/// Every crate Cargo resolves into `root` outside tests, `root` included.
fn resolved_closure<'a>(resolved: &'a ResolvedGraph, root: &'a str) -> BTreeSet<&'a str> {
    let mut closure = BTreeSet::new();
    let mut queue = vec![root];
    while let Some(name) = queue.pop() {
        if !closure.insert(name) {
            continue;
        }
        if let Some(linked) = resolved.get(name) {
            queue.extend(linked.iter().map(String::as_str));
        }
    }
    closure
}

/// Finds each root workspace crate that resolves one of
/// [`INSTALLER_ONLY_CRATES`] without resolving [`INSTALLER`], through any
/// chain of dependencies.
fn installer_reach_errors(resolved: &ResolvedGraph, root_members: &BTreeSet<String>) -> Vec<String> {
    let mut errors = Vec::new();
    for member in root_members {
        let closure = resolved_closure(resolved, member);
        if member == INSTALLER || closure.contains(INSTALLER) {
            continue;
        }
        for &heavy in INSTALLER_ONLY_CRATES {
            if closure.contains(heavy) {
                errors.push(format!(
                    "`{member}` links `{heavy}`, which only a program that depends on `{INSTALLER}` may"
                ));
            }
        }
    }
    errors
}

/// Compares what Cargo resolves into `crowbar-helpers` with [`ROOT_HELPER_CLOSURE`].
fn root_helper_closure_errors(resolved: &ResolvedGraph) -> Vec<String> {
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

fn load_combined_graph(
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

fn read_toml(path: &Path) -> Result<toml::Table, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    toml::from_str::<toml::Table>(&text).map_err(|err| format!("invalid TOML in {}: {err}", path.display()))
}

fn check_member_manifests(repo_root: &Path, manifests: &[PathBuf], errors: &mut Vec<String>) {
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

fn check_single_rustfmt(repo_root: &Path, errors: &mut Vec<String>) {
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

fn check_identical_clippy_configs(repo_root: &Path, errors: &mut Vec<String>) {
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

fn check_root_excludes(repo_root: &Path, errors: &mut Vec<String>) {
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

fn check_identical_workspace_lints(repo_root: &Path, errors: &mut Vec<String>) {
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

/// Compares each `deny.toml` `wrappers` list for [`DENY_WRAPPED_CRATES`] with
/// the root workspace crates that depend on that crate. [`validate_graph`]
/// decides which of those edges the layering allows, so `deny.toml` holds no
/// layering policy of its own.
fn deny_wrapper_errors(deny: &toml::Table, graph: &CrateGraph, root_members: &BTreeSet<String>) -> Vec<String> {
    let bans: Vec<&toml::Table> = deny
        .get("bans")
        .and_then(toml::Value::as_table)
        .and_then(|bans| bans.get("deny"))
        .and_then(toml::Value::as_array)
        .map(|entries| entries.iter().filter_map(toml::Value::as_table).collect())
        .unwrap_or_default();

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
            .map(|wrappers| wrappers.iter().filter_map(toml::Value::as_str).collect())
            .unwrap_or_default();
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

    fn valid_baseline_graph() -> CrateGraph {
        let crates = [
            ("crowbar-calc", vec![]),
            ("crowbar-fs", vec![("libc", DepKind::Normal)]),
            ("crowbar-ipc", vec![("serde", DepKind::Normal)]),
            (
                "crowbar-protocol",
                vec![("crowbar-ipc", DepKind::Normal), ("serde", DepKind::Normal)],
            ),
            ("crowbar-theme", vec![("crowbar-fs", DepKind::Normal)]),
            (
                "crowbar-actions",
                vec![
                    ("crowbar-fs", DepKind::Normal),
                    ("crowbar-ipc", DepKind::Normal),
                    ("crowbar-protocol", DepKind::Normal),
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
            ("crowbar-person", vec![("libc", DepKind::Normal)]),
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
        assert_edge_rejected("crowbaros-calc", "crowbaros-editor", DepKind::Normal);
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
        assert_edge_rejected("crowbar-ui", "crowbar-vendor-apps", DepKind::Normal);
        assert_edge_rejected("crowbar-vendor-apps", "crowbar-theme", DepKind::Normal);
        assert_edge_rejected("crowbar-vendor-apps", "fulcrum-wire", DepKind::Normal);
        assert_edge_rejected("crowbar-vendor-apps", "crowbar-cli", DepKind::Normal);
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
    fn the_root_helper_links_nothing_outside_its_list() {
        assert_edge_rejected("crowbar-helpers", "image", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "ureq", DepKind::Build);
        assert_edge_rejected("crowbar-person", "serde", DepKind::Normal);
        assert_edge_rejected("crowbar-ipc", "crowbar-fs", DepKind::Normal);
        assert_edge_rejected("crowbar-ipc", "rustix", DepKind::Normal);
        assert_edge_rejected("crowbar-helpers", "crowbar-protocol", DepKind::Normal);
        assert_edge_rejected("crowbar-person", "crowbar-protocol", DepKind::Normal);
        assert_edge_rejected("crowbar-ipc", "crowbar-protocol", DepKind::Normal);

        let mut graph = valid_baseline_graph();
        graph.crates.get_mut("crowbar-helpers").unwrap().deps.push(DepEdge {
            name: "tempfile".to_owned(),
            kind: DepKind::Dev,
        });
        validate_graph(&graph).unwrap();
    }

    fn resolved(edges: &[(&str, &[&str])]) -> ResolvedGraph {
        edges
            .iter()
            .map(|&(name, linked)| (name.to_owned(), linked.iter().map(|&dep| dep.to_owned()).collect()))
            .collect()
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
        grown
            .entry("serde_json".to_owned())
            .or_default()
            .insert("ureq".to_owned());
        let errors = root_helper_closure_errors(&grown);
        assert!(
            errors.iter().any(|msg| msg.contains("`ureq` is now linked")),
            "{errors:?}"
        );

        let mut shrunk = listed;
        shrunk.entry("serde_json".to_owned()).or_default().remove("indexmap");
        let errors = root_helper_closure_errors(&shrunk);
        assert!(
            errors.iter().any(|msg| msg.contains("`indexmap` is no longer linked")),
            "{errors:?}"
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
        leaked
            .entry("crowbar-actions".to_owned())
            .or_default()
            .insert("ruzstd".to_owned());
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
        let exact = deny_with_wrappers("fulcrum-wire", &["crowbar-actions", "crowbar-cli", "crowbar-lever"]);
        let errors = deny_wrapper_errors(&exact, &graph, &members);
        assert!(!errors.iter().any(|msg| msg.contains("`fulcrum-wire`")), "{errors:?}");

        let too_wide = deny_with_wrappers(
            "fulcrum-wire",
            &["crowbar-actions", "crowbar-cli", "crowbar-lever", "crowbar-notify"],
        );
        let errors = deny_wrapper_errors(&too_wide, &graph, &members);
        assert!(errors.iter().any(|msg| msg.contains("`fulcrum-wire`")), "{errors:?}");

        let too_narrow = deny_with_wrappers("fulcrum-wire", &["crowbar-actions"]);
        let errors = deny_wrapper_errors(&too_narrow, &graph, &members);
        assert!(errors.iter().any(|msg| msg.contains("`fulcrum-wire`")), "{errors:?}");

        let mut missing = too_narrow;
        missing["bans"]["deny"]
            .as_array_mut()
            .unwrap()
            .retain(|ban| ban.get("crate").and_then(toml::Value::as_str) != Some("crowbar-ui"));
        let errors = deny_wrapper_errors(&missing, &graph, &members);
        assert!(
            errors.iter().any(|msg| msg.contains("must restrict `crowbar-ui`")),
            "{errors:?}"
        );
    }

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
