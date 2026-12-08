// SPDX-License-Identifier: MIT
//! Workspace layering and hygiene verification across both CrowbarOS Cargo workspaces.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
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

/// Crates from outside the workspace whose `deny.toml` `wrappers` must list
/// exactly their dependents in the root workspace. Which workspace crate may
/// depend on which is decided here, by [`validate_graph`], and nowhere else.
const DENY_WRAPPED_CRATES: &[&str] = &["gpui-pre", "ureq", "backhand", "liblzma", "ruzstd"];

/// The vendor-app installer and the HTTP and archive crates it alone may
/// bring: a workspace crate that resolves any of the latter must have got
/// it through the installer.
const INSTALLER: &str = "crowbar-vendor-apps";

/// The apps that install vendor apps, and so the only apps that may link
/// [`INSTALLER`].
const INSTALLING_APPS: &[&str] = &["crowbaros-lever-settings", "crowbaros-software"];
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

/// The modules directly inside one module directory that still depend on
/// each other in cycles, and why. In every crate of both workspaces, at the
/// crate root and inside every module, a module outside its directory's knot
/// may be on no cycle, and a module named here that has left every cycle
/// must leave the list: a knot only shrinks.
struct ModuleKnot {
    src_dir: &'static str,
    modules: &'static [&'static str],
    reason: &'static str,
}

const MODULE_KNOTS: &[ModuleKnot] = &[ModuleKnot {
    src_dir: "compositor/src",
    modules: &[
        "agent",
        "agent_input",
        "agent_ops",
        "agent_workspaces",
        "ask",
        "backend",
        "capture",
        "client",
        "clipboard",
        "connections",
        "control",
        "cursor",
        "cursor_shape",
        "damage",
        "data_device",
        "default_scale",
        "dmabuf",
        "drag",
        "evidence",
        "explicit_sync",
        "fractional_scale",
        "globals",
        "grabs",
        "idle_inhibit",
        "layer",
        "limits",
        "lock",
        "modes",
        "output",
        "presentation",
        "primary_selection",
        "redraw",
        "render",
        "scene",
        "screencopy",
        "seat",
        "shares",
        "shm",
        "state",
        "surface",
        "thread_sockets",
        "trees",
        "viewporter",
        "virtual_input",
        "window_actions",
        "windows",
        "wlr_toplevels",
        "workspaces",
        "xcursor",
        "xdg",
        "xdg_foreign",
    ],
    reason: "each is a set of methods on the one `State` in `state`, which holds a field from each of them",
}];

/// The files of the apps and the libraries that hold `unsafe` code outside
/// tests, and why each must. Their other files may hold none, and a file
/// named here that holds none now must leave the list.
const APP_UNSAFE_FILES: &[(&str, &str)] = &[
    (
        "apps/viewer/src/pdf_document.rs",
        "the limits on the program that reads a PDF are set in that child before it runs, which only `pre_exec` can do",
    ),
    (
        "libs/crowbar-actions/src/terminal.rs",
        "the signal handlers that put the terminal back when the person stops a command are installed with `sigaction`",
    ),
    (
        "libs/crowbar-fs/src/inotify.rs",
        "the one inotify wrapper reads the kernel's event records from a byte buffer",
    ),
    (
        "libs/crowbar-fs/src/read.rs",
        "a file beneath a folder is opened and examined without following a link, by descriptor",
    ),
    (
        "libs/crowbar-ipc/src/frames/stream.rs",
        "a connection is made without blocking and waited for with `poll`",
    ),
    (
        "libs/crowbar-ipc/src/peer.rs",
        "who is at the other end of a socket is asked of the kernel",
    ),
    (
        "libs/crowbar-ipc/src/secret.rs",
        "the person's password is zeroed with writes the compiler may not leave out",
    ),
    (
        "libs/crowbar-ipc/src/shell_control.rs",
        "the control channel the shell is handed is adopted by its descriptor's number",
    ),
    (
        "libs/crowbar-vendor-apps/src/sys.rs",
        "a recipe's step is set up in its child before it runs, and stopped with the signals the person sends",
    ),
];

/// The files and folders the person's settings and the system's themes are
/// kept in, each with the one crate that names it. Every other crate takes
/// the name from that crate, so each has one definition of where it is.
const SETTINGS_FILE_OWNERS: &[(&str, &str)] = &[
    ("appearance.json", "libs/crowbar-theme"),
    ("current-theme.json", "libs/crowbar-theme"),
    ("wallpaper.rgba", "libs/crowbar-theme"),
    ("input.json", "libs/crowbar-actions"),
    ("power.json", "libs/crowbar-actions"),
    ("drawer.json", "libs/crowbar-protocol"),
    ("lever.json", "libs/crowbar-protocol"),
    ("dock.json", "base/launcher"),
    ("files.json", "apps/files"),
    (".config/crowbaros", "libs/crowbar-fs"),
    ("/usr/share/crowbaros/themes", "libs/crowbar-theme"),
];

/// Words that carry a meaning between programs, each with the one crate
/// that writes and reads them. Text that holds such words anywhere else,
/// outside tests, is a second definition of what they mean.
const PHRASE_OWNERS: &[(&str, &str)] = &[("at Fulcrum's ask", "libs/crowbar-ipc")];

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
        Layer::App => {
            matches!(dst_layer, Layer::Foundation | Layer::Domain | Layer::Ui)
                && (dep_name != INSTALLER || INSTALLING_APPS.contains(&src_name))
        }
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

    let mut resolved_errors = BTreeSet::new();
    for all_features in [false, true] {
        match load_resolved_graph(&repo_root.join("Cargo.toml"), all_features) {
            Ok(resolved) => {
                resolved_errors.extend(root_helper_closure_errors(&resolved));
                resolved_errors.extend(installer_reach_errors(&resolved, &root_members));
            }
            Err(err) => {
                resolved_errors.insert(err);
            }
        }
    }
    errors.extend(resolved_errors);

    check_member_manifests(repo_root, &member_manifests, &mut errors);
    check_workspace_dependencies(repo_root, &member_manifests, &mut errors);
    check_single_rustfmt(repo_root, &mut errors);
    check_identical_clippy_configs(repo_root, &mut errors);
    check_root_excludes(repo_root, &mut errors);
    check_identical_workspace_lints(repo_root, &mut errors);
    check_module_cycles(repo_root, &member_manifests, &mut errors);
    check_app_unsafe(repo_root, &member_manifests, &mut errors);
    check_settings_file_names(repo_root, &member_manifests, &mut errors);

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

/// What Cargo resolves for the workspace at `manifest_path`: with each
/// crate's default features, as Base builds it, or with every feature of
/// every member on, as CI builds and tests it.
fn load_resolved_graph(manifest_path: &Path, all_features: bool) -> Result<ResolvedGraph, String> {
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
fn check_workspace_dependencies(repo_root: &Path, manifests: &[PathBuf], errors: &mut Vec<String>) {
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

type ModuleGraph = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident(String),
    PathSep,
    Punct(char),
    Text(String),
}

fn check_module_cycles(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut src_dirs = BTreeSet::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if !src.is_dir() {
            continue;
        }
        let src_dir = src
            .strip_prefix(repo_root)
            .unwrap_or(&src)
            .to_string_lossy()
            .replace('\\', "/");
        let mut files = Vec::new();
        match read_rust_sources(&src, &src, &mut files) {
            Ok(()) => {
                for (scope, graph) in module_graphs(&files) {
                    let dir = std::iter::once(src_dir.clone())
                        .chain(scope)
                        .collect::<Vec<_>>()
                        .join("/");
                    errors.extend(module_cycle_errors(&dir, &graph, MODULE_KNOTS));
                    src_dirs.insert(dir);
                }
            }
            Err(err) => errors.push(err),
        }
    }
    for knot in MODULE_KNOTS {
        if !src_dirs.contains(knot.src_dir) {
            errors.push(format!(
                "MODULE_KNOTS names `{}`, which is not a module directory of a workspace crate: remove the entry",
                knot.src_dir
            ));
        }
    }
}

fn check_settings_file_names(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        if manifest_path.starts_with(repo_root.join("compositor")) || manifest_path.starts_with(repo_root.join("xtask"))
        {
            continue;
        }
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if src.is_dir()
            && let Err(err) = read_rust_sources(repo_root, &src, &mut files)
        {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    errors.extend(settings_file_name_errors(&files, SETTINGS_FILE_OWNERS));
    errors.extend(phrase_errors(&files, PHRASE_OWNERS));
}

fn phrase_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
    let mut errors = BTreeSet::new();
    for (path, source) in files {
        if path.ends_with("/tests.rs") || path.contains("/tests/") {
            continue;
        }
        for token in without_test_items(&code_tokens(source)).0 {
            let Token::Text(text) = token else {
                continue;
            };
            for (phrase, owner) in owners {
                if text.contains(phrase) && !path.starts_with(&format!("{owner}/src/")) {
                    errors.insert(format!(
                        "{path}: the words `{phrase}` are written and read by `{owner}`; ask it what a message means and do not match its text"
                    ));
                }
            }
        }
    }
    errors.into_iter().collect()
}

fn settings_file_name_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
    let mut errors = BTreeSet::new();
    for (path, source) in files {
        if path.ends_with("/tests.rs") || path.contains("/tests/") {
            continue;
        }
        for token in without_test_items(&code_tokens(source)).0 {
            let Token::Text(text) = token else {
                continue;
            };
            let names = |name: &str| {
                text.strip_suffix(name)
                    .is_some_and(|before| before.is_empty() || before.ends_with('/'))
            };
            if let Some((name, owner)) = owners.iter().find(|(name, _)| names(name))
                && !path.starts_with(&format!("{owner}/src/"))
            {
                errors.insert(format!(
                    "{path}: `{name}` is named by `{owner}`; take the name from there and do not spell it again"
                ));
            }
        }
    }
    errors.into_iter().collect()
}

fn check_app_unsafe(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if (src.starts_with(repo_root.join("apps")) || src.starts_with(repo_root.join("libs")))
            && src.is_dir()
            && let Err(err) = read_rust_sources(repo_root, &src, &mut files)
        {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    errors.extend(app_unsafe_errors(&files, APP_UNSAFE_FILES));
}

fn app_unsafe_errors(files: &[(String, String)], allowed: &[(&str, &str)]) -> Vec<String> {
    let holds_unsafe: BTreeSet<&str> = files
        .iter()
        .filter(|(path, source)| {
            let is_test_only = path.ends_with("/tests.rs") || path.contains("/tests/");
            !is_test_only
                && without_test_items(&code_tokens(source))
                    .0
                    .iter()
                    .any(|token| matches!(token, Token::Ident(word) if word == "unsafe"))
        })
        .map(|(path, _)| path.as_str())
        .collect();
    let mut errors = Vec::new();
    for path in &holds_unsafe {
        if !allowed.iter().any(|(file, _)| file == path) {
            errors.push(format!(
                "{path}: the apps and the libraries hold `unsafe` code only in the files APP_UNSAFE_FILES names; use a safe call from `rustix` or a library of ours, or name the file there with the reason"
            ));
        }
    }
    for (file, reason) in allowed {
        if !holds_unsafe.contains(file) {
            errors.push(format!(
                "APP_UNSAFE_FILES lists `{file}`, kept because \"{reason}\", but it holds no `unsafe` code now: remove the entry"
            ));
        }
    }
    errors
}

fn read_rust_sources(src_dir: &Path, dir: &Path, files: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("failed to read directory {}: {err}", dir.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|err| format!("failed to inspect entry in {}: {err}", dir.display()))?
            .path();
        if path.is_dir() {
            read_rust_sources(src_dir, &path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source =
                fs::read_to_string(&path).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
            files.push((path.strip_prefix(src_dir).unwrap_or(&path).to_path_buf(), source));
        }
    }
    Ok(())
}

fn module_cycle_errors(src_dir: &str, graph: &ModuleGraph, knots: &[ModuleKnot]) -> Vec<String> {
    let cycles = module_cycles(graph);
    let cyclic: BTreeSet<&str> = cycles.iter().flatten().map(String::as_str).collect();
    let knot = knots.iter().find(|knot| knot.src_dir == src_dir);
    let known: BTreeSet<&str> = knot
        .map(|knot| knot.modules.iter().copied().collect())
        .unwrap_or_default();

    let mut errors: Vec<String> = cycles
        .iter()
        .filter(|cycle| cycle.iter().any(|module| !known.contains(module.as_str())))
        .map(|cycle| {
            format!(
                "{src_dir}: modules depend on each other in a cycle: {}",
                cycle_text(cycle)
            )
        })
        .collect();
    if let Some(knot) = knot {
        for module in known.difference(&cyclic) {
            errors.push(format!(
                "{src_dir}: MODULE_KNOTS lists `{module}`, in the knot kept because \"{}\", but it is on no cycle now: remove it from the list",
                knot.reason
            ));
        }
    }
    errors
}

fn cycle_text(cycle: &[String]) -> String {
    let mut text = cycle.join(" -> ");
    if let Some(first) = cycle.first() {
        text.push_str(" -> ");
        text.push_str(first);
    }
    text
}

/// For the crate root and for every module that has modules of its own, the
/// graph of the modules directly inside it: an edge from one to another when
/// code outside tests anywhere under the first names something under the
/// second. The key is the module's path from the crate root.
fn module_graphs(files: &[(PathBuf, String)]) -> BTreeMap<Vec<String>, ModuleGraph> {
    let segments = |path: &Path| -> Vec<String> {
        module_path(path)
            .components()
            .filter_map(|part| part.as_os_str().to_str().map(str::to_owned))
            .collect()
    };
    let is_module_file = |path: &Path| {
        path.file_stem()
            .is_some_and(|stem| stem == "mod" || stem == "lib" || stem == "main")
    };

    let mut modules: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut test_only = Vec::new();
    let mut parsed = Vec::new();
    for (path, source) in files {
        let (tokens, test_modules) = without_test_items(&code_tokens(source));
        let module = module_path(path);
        for name in test_modules {
            test_only.push(module.join(format!("{name}.rs")));
            test_only.push(module.join(name));
        }
        let module = segments(path);
        if !module.is_empty() {
            modules.insert(module.clone());
        }
        let (inline, references) = absolute_references(&tokens, &module);
        modules.extend(inline);
        parsed.push((path, module, tokens, references));
    }
    let is_scope = |scope: &[String]| scope.is_empty() || modules.contains(scope);
    let is_child = |scope: &[String], name: &str| {
        let mut child = scope.to_vec();
        child.push(name.to_owned());
        is_scope(scope) && modules.contains(&child)
    };

    let mut graphs: BTreeMap<Vec<String>, ModuleGraph> = BTreeMap::new();
    for module in &modules {
        if let Some((name, scope)) = module.split_last()
            && is_scope(scope)
        {
            graphs
                .entry(scope.to_vec())
                .or_default()
                .insert(name.clone(), BTreeSet::new());
        }
    }

    let mut reexports: BTreeMap<Vec<String>, BTreeMap<String, String>> = BTreeMap::new();
    for (path, module, tokens, _) in &parsed {
        let own_file = is_module_file(path)
            || modules
                .iter()
                .any(|other| other.len() > module.len() && other.starts_with(module));
        if !own_file {
            continue;
        }
        for (target, name) in reexported_names(tokens, module, &|name| is_child(module, name)) {
            reexports.entry(module.clone()).or_default().insert(name, target);
        }
    }

    for (path, _, _, references) in &parsed {
        let is_test_only = path.file_name().is_some_and(|name| name == "tests.rs")
            || path.components().any(|part| part.as_os_str() == "tests")
            || test_only.iter().any(|skipped| path.starts_with(skipped));
        if is_test_only {
            continue;
        }
        for (module, reference) in references {
            let shared = module
                .iter()
                .zip(reference)
                .take_while(|(ours, theirs)| ours == theirs)
                .count();
            let (Some(from), Some(named)) = (module.get(shared), reference.get(shared)) else {
                continue;
            };
            let scope = &module[..shared];
            let to = if is_child(scope, named) {
                Some(named)
            } else {
                reexports.get(scope).and_then(|names| names.get(named))
            };
            if let Some(to) = to
                && to != from
                && let Some(edges) = graphs.get_mut(scope).and_then(|graph| graph.get_mut(from))
            {
                edges.insert(to.clone());
            }
        }
    }
    graphs
}

fn module_path(path: &Path) -> PathBuf {
    let stem = path.with_extension("");
    let is_root_file = stem
        .file_name()
        .is_some_and(|name| name == "mod" || name == "lib" || name == "main");
    match stem.parent() {
        Some(parent) if is_root_file => parent.to_path_buf(),
        _ => stem,
    }
}

fn code_tokens(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let at = |index: usize| chars.get(index).copied();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut tokens = Vec::new();
    let mut i = 0;
    while let Some(c) = at(i) {
        match c {
            '/' if at(i + 1) == Some('/') => {
                while at(i).is_some_and(|c| c != '\n') {
                    i += 1;
                }
            }
            '/' if at(i + 1) == Some('*') => {
                let mut depth = 1_usize;
                i += 2;
                while depth > 0 && i < chars.len() {
                    match (at(i), at(i + 1)) {
                        (Some('/'), Some('*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some('*'), Some('/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
            }
            '"' => {
                let end = string_end(&chars, i + 1);
                tokens.push(Token::Text(
                    chars[i + 1..end.saturating_sub(1).max(i + 1)].iter().collect(),
                ));
                i = end;
            }
            '\'' => {
                i = match (at(i + 1), at(i + 2)) {
                    (Some('\\'), _) => {
                        let mut end = i + 3;
                        while at(end).is_some_and(|c| c != '\'') {
                            end += 1;
                        }
                        end + 1
                    }
                    (Some(_), Some('\'')) => i + 3,
                    _ => i + 1,
                };
            }
            ':' if at(i + 1) == Some(':') => {
                tokens.push(Token::PathSep);
                i += 2;
            }
            c if is_word(c) => {
                let start = i;
                while at(i).is_some_and(is_word) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let hashes = chars[i..].iter().take_while(|&&c| c == '#').count();
                if matches!(word.as_str(), "r" | "br" | "cr") && at(i + hashes) == Some('"') {
                    let start = i + hashes + 1;
                    let end = raw_string_end(&chars, start, hashes);
                    tokens.push(Token::Text(
                        chars[start..end.saturating_sub(hashes + 1).max(start)].iter().collect(),
                    ));
                    i = end;
                } else {
                    tokens.push(Token::Ident(word));
                }
            }
            c if c.is_whitespace() => i += 1,
            c => {
                tokens.push(Token::Punct(c));
                i += 1;
            }
        }
    }
    tokens
}

fn string_end(chars: &[char], mut i: usize) -> usize {
    while let Some(&c) = chars.get(i) {
        match c {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

fn raw_string_end(chars: &[char], mut i: usize, hashes: usize) -> usize {
    while let Some(&c) = chars.get(i) {
        i += 1;
        if c == '"' && chars[i..].iter().take_while(|&&c| c == '#').count() >= hashes {
            return i + hashes;
        }
    }
    chars.len()
}

fn spells(tokens: &[Token], spelling: &[&str]) -> bool {
    tokens.len() >= spelling.len()
        && tokens.iter().zip(spelling).all(|(token, &text)| match token {
            Token::Ident(word) => word == text,
            Token::PathSep => text == "::",
            Token::Punct(c) => text.chars().eq([*c]),
            Token::Text(_) => false,
        })
}

fn without_test_items(tokens: &[Token]) -> (Vec<Token>, Vec<String>) {
    let mut kept = Vec::new();
    let mut test_modules = Vec::new();
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        if !spells(&tokens[i..], &["#", "[", "cfg", "(", "test", ")", "]"]) {
            kept.push(token.clone());
            i += 1;
            continue;
        }
        let end = item_end(tokens, i + 7);
        if let [.., Token::Ident(keyword), Token::Ident(name), Token::Punct(';')] = &tokens[i..end]
            && keyword == "mod"
        {
            test_modules.push(name.clone());
        }
        i = end;
    }
    (kept, test_modules)
}

fn item_end(tokens: &[Token], mut start: usize) -> usize {
    while spells(&tokens[start..], &["#", "["]) {
        start = group_end(tokens, start + 1);
    }
    if spells(&tokens[start..], &["pub", "("]) {
        start = group_end(tokens, start + 1);
    } else if spells(&tokens[start..], &["pub"]) {
        start += 1;
    }
    let word = |index: usize| match tokens.get(index) {
        Some(Token::Ident(word)) => word.as_str(),
        _ => "",
    };
    let ends_at_semicolon = matches!(word(start), "use" | "static" | "type" | "let")
        || (word(start) == "const" && !matches!(word(start + 1), "fn" | "unsafe" | "async" | "extern"));
    let is_item = ends_at_semicolon
        || matches!(
            word(start),
            "fn" | "mod"
                | "impl"
                | "struct"
                | "enum"
                | "trait"
                | "union"
                | "unsafe"
                | "async"
                | "extern"
                | "const"
                | "macro_rules"
        );
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(close @ (')' | ']' | '}')) => {
                if depth == 0 {
                    return index;
                }
                depth -= 1;
                if depth == 0 && *close == '}' && !ends_at_semicolon {
                    return index + 1;
                }
            }
            Token::Punct(';') if depth == 0 => return index + 1,
            Token::Punct(',') if depth == 0 && !is_item => return index + 1,
            _ => {}
        }
    }
    tokens.len()
}

fn group_end(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

type ModulePath = Vec<String>;

/// The modules the tokens declare with a body, and every path the code names
/// from the crate root, from itself, or from a module above it: each as the
/// module that names it and the path written out from the crate root.
/// `module` is the path of the module the tokens are the file of.
fn absolute_references(
    tokens: &[Token],
    module: &[String],
) -> (BTreeSet<ModulePath>, BTreeSet<(ModulePath, ModulePath)>) {
    let mut declared = BTreeSet::new();
    let mut found = BTreeSet::new();
    let root_names: BTreeSet<&str> = tokens
        .windows(5)
        .filter_map(|window| match window {
            [first, second, third, Token::Ident(name), Token::Punct(';')]
                if spells(&[first.clone(), second.clone(), third.clone()], &["use", "crate", "as"])
                    || spells(
                        &[first.clone(), second.clone(), third.clone()],
                        &["crate", "self", "as"],
                    ) =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    let mut braces = 0_usize;
    let mut inline_modules: Vec<(usize, String)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('{') => {
                if index >= 2
                    && spells(&tokens[index - 2..], &["mod"])
                    && let Token::Ident(name) = &tokens[index - 1]
                {
                    inline_modules.push((braces, name.clone()));
                    let mut path = module.to_vec();
                    path.extend(inline_modules.iter().map(|(_, name)| name.clone()));
                    declared.insert(path);
                }
                braces += 1;
            }
            Token::Punct('}') => {
                braces = braces.saturating_sub(1);
                if inline_modules.last().is_some_and(|(depth, _)| *depth == braces) {
                    inline_modules.pop();
                }
            }
            Token::Ident(word)
                if (matches!(word.as_str(), "crate" | "super" | "self") || root_names.contains(word.as_str()))
                    && !(index > 0 && tokens[index - 1] == Token::PathSep)
                    && tokens.get(index + 1) == Some(&Token::PathSep) =>
            {
                let mut here: Vec<String> = module.to_vec();
                here.extend(inline_modules.iter().map(|(_, name)| name.clone()));
                let mut supers = 0;
                while spells(&tokens[index + 2 * supers..], &["super", "::"]) {
                    supers += 1;
                }
                let (base, rest) = match word.as_str() {
                    "crate" => (Vec::new(), index + 2),
                    name if root_names.contains(name) => (Vec::new(), index + 2),
                    "self" => (here.clone(), index + 2),
                    _ if supers <= here.len() => (here[..here.len() - supers].to_vec(), index + 2 * supers),
                    _ => continue,
                };
                let mut paths = Vec::new();
                use_tree_imports(&tokens[rest..path_end(tokens, rest)], &[], &mut paths);
                for (path, _) in paths {
                    let mut absolute = base.clone();
                    absolute.extend(path);
                    found.insert((here.clone(), absolute));
                }
            }
            _ => {}
        }
    }
    (declared, found)
}

/// Where the path that starts at `start` ends: after its last segment, or
/// after the group of a `use` tree.
fn path_end(tokens: &[Token], start: usize) -> usize {
    let mut index = start;
    loop {
        match tokens.get(index) {
            Some(Token::Ident(_)) => index += 1,
            Some(Token::Punct('{')) => return group_end(tokens, index),
            _ => return index,
        }
        match tokens.get(index) {
            Some(Token::PathSep) => index += 1,
            Some(Token::Ident(word)) if word == "as" => return (index + 2).min(tokens.len()),
            _ => return index,
        }
    }
}

/// The names a module's own file brings in from the modules directly inside
/// it, each with the module it comes from: another module that names one of
/// them through this module depends on that one.
fn reexported_names(tokens: &[Token], module: &[String], is_child: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut reexports = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !spells(&tokens[i..], &["use"]) {
            i += 1;
            continue;
        }
        let end = tokens[i..]
            .iter()
            .position(|token| *token == Token::Punct(';'))
            .map_or(tokens.len(), |offset| i + offset);
        let mut imports = Vec::new();
        use_tree_imports(&tokens[i + 1..end], &[], &mut imports);
        for (path, name) in imports {
            let path = match path.first().map(String::as_str) {
                Some("self") => &path[1..],
                Some("crate") if path.len() > module.len() && path[1..=module.len()] == *module => {
                    &path[module.len() + 1..]
                }
                Some("crate" | "super") => continue,
                _ => &path[..],
            };
            if let [child, _, ..] = path
                && is_child(child)
            {
                reexports.push((child.clone(), name));
            }
        }
        i = end + 1;
    }
    reexports
}

/// Every name a `use` tree brings into scope, each with the full path it stands for.
fn use_tree_imports(tokens: &[Token], prefix: &[String], imports: &mut Vec<(Vec<String>, String)>) {
    let mut start = 0;
    let mut depth = 0_usize;
    for index in 0..=tokens.len() {
        match tokens.get(index) {
            Some(Token::Punct('{')) => depth += 1,
            Some(Token::Punct('}')) => depth = depth.saturating_sub(1),
            Some(Token::Punct(',')) | None if depth == 0 => {
                use_branch_imports(&tokens[start..index], prefix, imports);
                start = index + 1;
            }
            _ => {}
        }
    }
}

fn use_branch_imports(tokens: &[Token], prefix: &[String], imports: &mut Vec<(Vec<String>, String)>) {
    let mut path = prefix.to_vec();
    let mut alias = None;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('{') => {
                let end = group_end(tokens, index).saturating_sub(1).max(index + 1);
                use_tree_imports(&tokens[index + 1..end], &path, imports);
                return;
            }
            Token::Punct(_) | Token::Text(_) => return,
            Token::PathSep => {}
            Token::Ident(word) if word == "as" => {
                if let Some(Token::Ident(name)) = tokens.get(index + 1) {
                    alias = Some(name.clone());
                }
                break;
            }
            Token::Ident(word) if word == "self" && !path.is_empty() => {}
            Token::Ident(word) => path.push(word.clone()),
        }
    }
    if let Some(name) = alias.or_else(|| path.last().cloned()) {
        imports.push((path, name));
    }
}

fn module_cycles(graph: &ModuleGraph) -> BTreeSet<Vec<String>> {
    let mut cycles = BTreeSet::new();
    for (from, targets) in graph {
        for to in targets {
            if let Some(cycle) = shortest_path(graph, to, from) {
                cycles.insert(from_first_by_name(cycle));
            }
        }
    }
    cycles
}

fn from_first_by_name(mut cycle: Vec<String>) -> Vec<String> {
    let first = cycle
        .iter()
        .enumerate()
        .min_by_key(|&(_, name)| name)
        .map_or(0, |(index, _)| index);
    cycle.rotate_left(first);
    cycle
}

fn shortest_path(graph: &ModuleGraph, from: &str, to: &str) -> Option<Vec<String>> {
    let mut previous: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(node) = queue.pop_front() {
        if node == to {
            let mut path = vec![node.to_owned()];
            let mut at = node;
            while let Some(&before) = previous.get(at) {
                path.push(before.to_owned());
                at = before;
            }
            path.reverse();
            return Some(path);
        }
        for next in graph.get(node).into_iter().flatten() {
            if next != from && !previous.contains_key(next.as_str()) {
                previous.insert(next, node);
                queue.push_back(next);
            }
        }
    }
    None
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
        let exact = deny_with_wrappers("ureq", &["crowbar-vendor-apps"]);
        let errors = deny_wrapper_errors(&exact, &graph, &members);
        assert!(!errors.iter().any(|msg| msg.contains("`ureq`")), "{errors:?}");

        let too_wide = deny_with_wrappers("ureq", &["crowbar-vendor-apps", "crowbar-notify"]);
        let errors = deny_wrapper_errors(&too_wide, &graph, &members);
        assert!(errors.iter().any(|msg| msg.contains("`ureq`")), "{errors:?}");

        let too_narrow = deny_with_wrappers("ureq", &[]);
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

    fn cycles_in(files: &[(&str, &str)]) -> Vec<String> {
        let files: Vec<(PathBuf, String)> = files
            .iter()
            .map(|&(path, source)| (PathBuf::from(path), source.to_owned()))
            .collect();
        module_cycles(&module_graphs(&files).remove(&Vec::new()).unwrap_or_default())
            .iter()
            .map(|cycle| cycle_text(cycle))
            .collect()
    }

    fn cycles_at(scope: &[&str], files: &[(&str, &str)]) -> Vec<String> {
        let files: Vec<(PathBuf, String)> = files
            .iter()
            .map(|&(path, source)| (PathBuf::from(path), source.to_owned()))
            .collect();
        let scope: Vec<String> = scope.iter().map(|&name| name.to_owned()).collect();
        module_cycles(&module_graphs(&files).remove(&scope).unwrap_or_default())
            .iter()
            .map(|cycle| cycle_text(cycle))
            .collect()
    }

    #[test]
    fn modules_inside_a_module_may_not_depend_on_each_other_either() {
        let files = [
            ("lib.rs", "pub mod service;\npub mod store;\n"),
            (
                "service/mod.rs",
                "mod ops;\nmod queue;\nmod turns;\npub use turns::Turn;\n",
            ),
            (
                "service/ops.rs",
                "use super::queue::Queue;\nfn run() { crate::store::open(); }\n",
            ),
            (
                "service/queue.rs",
                "use crate::service::{ops::run, Turn};\npub struct Queue;\n",
            ),
            (
                "service/turns.rs",
                "pub struct Turn;\nfn next() { super::queue::Queue; }\n",
            ),
            ("store.rs", "pub fn open() {}\n"),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(
            cycles_at(&["service"], &files),
            ["ops -> queue -> ops", "queue -> turns -> queue"]
        );
    }

    #[test]
    fn a_module_and_the_modules_inside_it_are_not_a_cycle() {
        let files = [
            (
                "a.rs",
                "mod inner;\nmod other;\npub struct Shared;\nfn run() { inner::start(); self::other::stop(); }\n",
            ),
            (
                "a/inner.rs",
                "use super::Shared;\npub(super) fn start() { super::other::stop(); }\n",
            ),
            ("a/other.rs", "use crate::a::Shared;\npub(super) fn stop() {}\n"),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(cycles_at(&["a"], &files), Vec::<String>::new());
    }

    #[test]
    fn a_settings_file_is_named_in_one_crate_and_nowhere_else() {
        let owners = [("appearance.json", "libs/crowbar-theme")];
        let files = [
            (
                "libs/crowbar-theme/src/store.rs".to_owned(),
                "pub const APPEARANCE_FILE_NAME: &str = \"appearance.json\";\n".to_owned(),
            ),
            (
                "apps/shell/src/theme.rs".to_owned(),
                concat!(
                    "// reads appearance.json\n",
                    "fn path() -> PathBuf { config(crowbar_theme::APPEARANCE_FILE_NAME) }\n",
                    "const NOTE: &str = \"saved in appearance.json, beside the theme\";\n",
                    "#[cfg(test)]\nmod tests { const FILE: &str = \"appearance.json\"; }\n",
                )
                .to_owned(),
            ),
            (
                "apps/shell/src/tests.rs".to_owned(),
                "const FILE: &str = \"appearance.json\";\n".to_owned(),
            ),
        ];
        assert_eq!(settings_file_name_errors(&files, &owners), Vec::<String>::new());

        let spelled_again = [(
            "base/portal/src/appearance.rs".to_owned(),
            "fn path(dir: &Path) -> PathBuf { dir.join(\"appearance.json\") }\nconst RAW: &str = r#\"appearance.json\"#;\n"
                .to_owned(),
        )];
        let errors = settings_file_name_errors(&spelled_again, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");

        assert!(
            errors[0].starts_with("base/portal/src/appearance.rs: `appearance.json` is named by `libs/crowbar-theme`"),
            "{errors:?}"
        );

        let under_a_folder = [(
            "apps/files/src/state.rs".to_owned(),
            "const SAVED: &str = \".config/crowbaros/appearance.json\";\nconst OTHER: &str = \"my-appearance.json\";\n"
                .to_owned(),
        )];
        let errors = settings_file_name_errors(&under_a_folder, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[test]
    fn words_that_carry_a_meaning_between_programs_are_written_in_one_crate() {
        let owners = [("at Fulcrum's ask", "libs/crowbar-ipc")];
        let files = [
            (
                "libs/crowbar-ipc/src/root_helper/ask.rs".to_owned(),
                "const REFUSED: &str = \"Refused at Fulcrum's ask\";\n".to_owned(),
            ),
            (
                "apps/monitor/src/services.rs".to_owned(),
                "/// Waits for the person's yes at Fulcrum's ask.\nfn run() {}\n#[cfg(test)]\nmod tests { const NO: &str = \"Refused at Fulcrum's ask.\"; }\n"
                    .to_owned(),
            ),
        ];
        assert_eq!(phrase_errors(&files, &owners), Vec::<String>::new());

        let matched_by_hand = [(
            "lever/src/service/root_asks.rs".to_owned(),
            "fn refused(message: &str) -> bool { message.starts_with(\"Refused at Fulcrum's ask\") }\n".to_owned(),
        )];
        let errors = phrase_errors(&matched_by_hand, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("lever/src/service/root_asks.rs: the words `at Fulcrum's ask`"),
            "{errors:?}"
        );
    }

    #[test]
    fn an_app_holds_unsafe_code_only_in_the_files_named_for_it() {
        let files = [
            (
                "apps/viewer/src/pdf.rs".to_owned(),
                "fn run() { unsafe { limit() } }\n".to_owned(),
            ),
            (
                "apps/viewer/src/page.rs".to_owned(),
                "// unsafe\nconst NOTE: &str = \"unsafe\";\nfn draw() {}\n".to_owned(),
            ),
            (
                "apps/monitor/src/system.rs".to_owned(),
                "fn uid() -> u32 { 0 }\n#[cfg(test)]\nmod tests { fn t() { unsafe { libc::getuid() }; } }\n".to_owned(),
            ),
            (
                "apps/monitor/src/tests.rs".to_owned(),
                "fn t() { unsafe { libc::getuid() }; }\n".to_owned(),
            ),
        ];
        let named = [("apps/viewer/src/pdf.rs", "the child's limits are set before it runs")];
        assert_eq!(app_unsafe_errors(&files, &named), Vec::<String>::new());

        let errors = app_unsafe_errors(&files, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("apps/viewer/src/pdf.rs: the apps and the libraries hold `unsafe` code only"),
            "{errors:?}"
        );

        let stale = [named[0], ("apps/viewer/src/page.rs", "it once mapped a file")];
        let errors = app_unsafe_errors(&files, &stale);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("`apps/viewer/src/page.rs`") && errors[0].contains("remove the entry"),
            "{errors:?}"
        );
    }

    #[test]
    fn the_crate_root_under_another_name_is_still_the_crate_root() {
        let cycles = cycles_in(&[
            (
                "lib.rs",
                "extern crate self as this;\npub mod a;\npub mod b;\npub mod c;\n",
            ),
            ("a.rs", "use crate as root;\nfn run() { root::b::go(); }\n"),
            ("b.rs", "pub fn go() { crate::a::run(); }\n"),
            ("c.rs", "fn run() { root::a::run(); }\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn a_module_written_inside_a_file_is_a_module_too() {
        let files = [
            (
                "lib.rs",
                "pub mod a;\nmod b {\n    pub fn run() { crate::a::start(); }\n}\n",
            ),
            (
                "a.rs",
                "pub fn start() { crate::b::run(); }\nmod x { fn f() { super::y::g(); } }\nmod y { fn g() { super::x::f(); } }\n",
            ),
        ];
        assert_eq!(cycles_in(&files), ["a -> b -> a"]);
        assert_eq!(cycles_at(&["a"], &files), ["x -> y -> x"]);
    }

    #[test]
    fn a_cycle_two_levels_down_is_found_where_it_is() {
        let files = [
            ("a/mod.rs", "mod b;\n"),
            ("a/b/mod.rs", "mod x;\nmod y;\n"),
            ("a/b/x.rs", "use super::y::Y;\n"),
            ("a/b/y/mod.rs", "mod deep;\npub struct Y;\n"),
            ("a/b/y/deep.rs", "fn f() { super::super::x::run(); }\n"),
        ];
        assert_eq!(cycles_at(&["a"], &files), Vec::<String>::new());
        assert_eq!(cycles_at(&["a", "b"], &files), ["x -> y -> x"]);
    }

    #[test]
    fn two_modules_that_use_each_other_are_a_cycle() {
        let cycles = cycles_in(&[
            ("lib.rs", "pub mod a;\npub mod b;\n"),
            ("a.rs", "use crate::b::Thing;\n"),
            ("b.rs", "pub struct Thing;\nfn run() { crate::a::start(); }\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn a_cycle_through_three_modules_is_found_in_their_submodules() {
        let cycles = cycles_in(&[
            ("a/mod.rs", "mod inner;\n"),
            ("a/inner.rs", "pub(crate) fn start() { crate::b::run(); }\n"),
            ("b.rs", "use crate::c::Thing;\n"),
            ("c/mod.rs", "mod deep;\n"),
            ("c/deep/mod.rs", "use crate::a;\n"),
            ("d.rs", "use crate::{a, b, c};\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> c -> a"]);
    }

    #[test]
    fn a_grouped_import_names_every_module_in_it() {
        let cycles = cycles_in(&[
            (
                "a.rs",
                "use crate::{\n    b::{Thing, other::Deep},\n    c,\n    d::self,\n};\n",
            ),
            ("b.rs", "use crate::a::One;\n"),
            ("c.rs", "use crate::a::Two;\n"),
            ("d.rs", "use crate::{a::Three};\n"),
            ("other.rs", "use crate::a;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a", "a -> c -> a", "a -> d -> a"]);
    }

    #[test]
    fn a_reference_in_a_comment_or_a_string_is_not_an_edge() {
        let cycles = cycles_in(&[
            (
                "a.rs",
                concat!(
                    "//! Works with [`crate::b`].\n",
                    "// use crate::b;\n",
                    "/* crate::b /* crate::b */ crate::b */\n",
                    "/// See [`crate::b::Thing`].\n",
                    "const NOTE: &str = \"crate::b // \";\n",
                    "const RAW: &str = r#\"use crate::b; \"quoted\" /* \"#;\n",
                    "const QUOTE: char = '\"';\n",
                    "fn first<'a>(text: &'a str) -> &'a str { text }\n",
                ),
            ),
            ("b.rs", "use crate::a::first;\n"),
        ]);
        assert_eq!(cycles, Vec::<String>::new());
    }

    #[test]
    fn a_reference_in_test_code_is_not_an_edge() {
        let cycles = cycles_in(&[
            (
                "a/mod.rs",
                concat!(
                    "#[cfg(test)]\nuse crate::b::fixture;\n",
                    "#[cfg(test)]\npub(crate) fn seeded<A, B>() -> crate::b::Thing { crate::b::Thing }\n",
                    "#[cfg(test)]\nmod fixtures;\n",
                    "#[cfg(test)]\nmod tests;\n",
                    "#[cfg(test)]\n#[path = \"elsewhere.rs\"]\nmod inline {\n    use crate::b::Thing;\n    fn check() { if true { crate::b::run(); } }\n}\n",
                    "pub struct One;\n",
                ),
            ),
            ("a/fixtures.rs", "use crate::b::Thing;\n"),
            ("a/tests.rs", "use crate::b::Thing;\n"),
            ("a/tests/deep.rs", "use crate::b::Thing;\n"),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, Vec::<String>::new());
    }

    #[test]
    fn code_after_a_test_item_still_counts() {
        let cycles = cycles_in(&[
            (
                "a.rs",
                "#[cfg(test)]\nconst SEED: [u8; 2] = [1, 2];\n#[cfg(test)]\nmod tests { fn t() {} }\nuse crate::b::Thing;\n",
            ),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn super_is_an_edge_only_where_it_reaches_the_crate_root() {
        let to_a = ("b.rs", "use crate::a::One;\n");
        assert_eq!(
            cycles_in(&[("a/mod.rs", "use super::b::Thing;\n"), to_a]),
            ["a -> b -> a"]
        );
        assert_eq!(cycles_in(&[("a.rs", "use super::{b, c};\n"), to_a]), ["a -> b -> a"]);
        assert_eq!(
            cycles_in(&[("a.rs", "mod b;\n"), ("a/inner.rs", "use super::super::b;\n"), to_a]),
            ["a -> b -> a"]
        );
        assert_eq!(
            cycles_in(&[("a.rs", "mod b;\n"), ("a/inner.rs", "use super::b::Thing;\n"), to_a]),
            Vec::<String>::new()
        );
        assert_eq!(
            cycles_in(&[("a.rs", "mod b {}\nmod inner {\n    use super::b;\n}\n"), to_a]),
            Vec::<String>::new()
        );
        assert_eq!(
            cycles_in(&[
                ("a.rs", "mod inner {\n    fn f() { super::super::b::run(); }\n}\n"),
                to_a
            ]),
            ["a -> b -> a"]
        );
    }

    #[test]
    fn a_name_the_crate_root_imports_stands_for_its_module() {
        let cycles = cycles_in(&[
            (
                "lib.rs",
                "pub mod a;\npub mod b;\npub use b::{Thing, deep::Other as Renamed};\n",
            ),
            ("a.rs", "use crate::Renamed;\n"),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn a_directory_of_binaries_is_not_a_module() {
        let cycles = cycles_in(&[
            ("main.rs", "use crate::a;\n"),
            ("bin/tool.rs", "use crate::a;\n"),
            ("bin/tool/part.rs", "use crate::b;\n"),
            ("a.rs", "use crate::bin;\n"),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, Vec::<String>::new());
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
    fn a_name_the_crate_root_imports_in_a_group_stands_for_its_module() {
        let cycles = cycles_in(&[
            (
                "lib.rs",
                "pub mod a;\npub mod b;\npub mod c;\npub use crate::{b::Thing as Renamed, c::{self, deep::Other}};\n",
            ),
            ("a.rs", "use crate::{Renamed, Other};\n"),
            ("b.rs", "use crate::a::One;\n"),
            ("c.rs", "use crate::a::Two;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a", "a -> c -> a"]);
    }

    #[test]
    fn a_knot_passes_until_a_module_leaves_it_and_takes_in_no_other() {
        let graph = |edges: &[(&str, &[&str])]| -> ModuleGraph {
            edges
                .iter()
                .map(|&(name, targets)| {
                    (
                        name.to_owned(),
                        targets.iter().map(|&target| target.to_owned()).collect(),
                    )
                })
                .collect()
        };
        let knots = [ModuleKnot {
            src_dir: "some/src",
            modules: &["a", "b", "c"],
            reason: "the three share one state",
        }];
        let knotted = graph(&[("a", &["b"]), ("b", &["a", "c"]), ("c", &["b"]), ("d", &["a"])]);
        assert_eq!(module_cycle_errors("some/src", &knotted, &knots), Vec::<String>::new());

        let errors = module_cycle_errors("other/src", &knotted, &knots);
        assert_eq!(errors.len(), 2, "{errors:?}");

        let joined = graph(&[("a", &["b"]), ("b", &["a", "c"]), ("c", &["b", "d"]), ("d", &["c"])]);
        assert_eq!(
            module_cycle_errors("some/src", &joined, &knots),
            ["some/src: modules depend on each other in a cycle: c -> d -> c"]
        );

        let left = graph(&[("a", &["b"]), ("b", &["a"]), ("c", &["b"])]);
        let errors = module_cycle_errors("some/src", &left, &knots);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("lists `c`"), "{errors:?}");
        assert!(errors[0].contains("the three share one state"), "{errors:?}");
        assert!(errors[0].contains("remove it from the list"), "{errors:?}");
    }
}
