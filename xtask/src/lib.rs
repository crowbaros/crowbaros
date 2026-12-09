// SPDX-License-Identifier: MIT
//! Workspace layering and hygiene verification across both CrowbarOS Cargo workspaces.

mod adapters;
mod field_users;
mod hygiene;
mod layers;
mod manifests;
mod modules;
mod parity;
mod parts;
mod programs;
mod source;
mod struct_knots;
mod structs;
mod test_hooks;
mod wire;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub use layers::{classify_crate, validate_graph};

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

/// A table made from the code, which a check then lets only shrink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ratchet {
    /// The modules on a cycle of calls of the methods of a type they share.
    StructKnots,
    /// The modules that reach into each field of a struct they share.
    FieldUsers,
}

/// The file that holds `ratchet`, from the repository root, and the source
/// it would have: with every row the code gives now, or, when `pruned`, with
/// the rows it has that the code still gives.
pub fn ratchet_source(repo_root: &Path, ratchet: Ratchet, pruned: bool) -> Result<(&'static str, String), String> {
    structs::ratchet_source(repo_root, &member_manifests(repo_root)?, ratchet, pruned)
}

/// One line for each type that the modules directly inside one directory of
/// a workspace crate share: the directory, the type, how many of the modules
/// hold `impl` blocks of it, and how many modules are on a cycle of calls
/// of its methods.
pub fn shared_types(repo_root: &Path) -> Result<Vec<String>, String> {
    structs::shared_type_lines(repo_root, &member_manifests(repo_root)?)
}

fn member_manifests(repo_root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut member_manifests = Vec::new();
    layers::load_combined_graph(repo_root, &mut member_manifests, &mut BTreeSet::new())?;
    Ok(member_manifests)
}

/// Resolves the repository root from the `xtask` manifest directory.
pub fn repo_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf)
}

/// Runs all workspace layering and repository hygiene checks against `repo_root`.
pub fn check_repo(repo_root: &Path) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    let mut member_manifests = Vec::new();
    let mut root_members = BTreeSet::new();

    match layers::load_combined_graph(repo_root, &mut member_manifests, &mut root_members) {
        Ok(graph) => {
            if let Err(mut graph_errors) = validate_graph(&graph) {
                errors.append(&mut graph_errors);
            }
            match manifests::read_toml(&repo_root.join("deny.toml")) {
                Ok(deny) => errors.extend(layers::deny_wrapper_errors(&deny, &graph, &root_members)),
                Err(err) => errors.push(err),
            }
        }
        Err(err) => errors.push(err),
    }

    let mut resolved_errors = BTreeSet::new();
    for all_features in [false, true] {
        match layers::load_resolved_graph(&repo_root.join("Cargo.toml"), all_features) {
            Ok(resolved) => {
                resolved_errors.extend(layers::root_helper_closure_errors(&resolved));
                resolved_errors.extend(layers::installer_reach_errors(&resolved, &root_members));
            }
            Err(err) => {
                resolved_errors.insert(err);
            }
        }
    }
    errors.extend(resolved_errors);

    manifests::check_member_manifests(repo_root, &member_manifests, &mut errors);
    manifests::check_workspace_dependencies(repo_root, &member_manifests, &mut errors);
    manifests::check_test_feature_names(repo_root, &member_manifests, &mut errors);
    manifests::check_single_rustfmt(repo_root, &mut errors);
    manifests::check_identical_clippy_configs(repo_root, &mut errors);
    manifests::check_root_excludes(repo_root, &mut errors);
    manifests::check_identical_workspace_lints(repo_root, &mut errors);
    modules::check_module_cycles(repo_root, &member_manifests, &mut errors);
    hygiene::check_unsafe_code(repo_root, &member_manifests, &mut errors);
    hygiene::check_names_with_one_owner(repo_root, &member_manifests, &mut errors);
    test_hooks::check_test_hooks(repo_root, &member_manifests, &mut errors);
    structs::check_shared_structs(repo_root, &member_manifests, &mut errors);
    parts::check_part_state(repo_root, &mut errors);
    adapters::check_adapter_boundaries(repo_root, &mut errors);
    wire::check_wire_literals(repo_root, &member_manifests, &mut errors);
    parity::check_parity(repo_root, &mut errors);

    if errors.is_empty() { Ok(()) } else { Err(errors) }
}
