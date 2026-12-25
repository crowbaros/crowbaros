use crate::harness::Failure;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const SETTINGS: &str = ".codex";

#[derive(Default)]
pub(super) struct Copies(BTreeMap<String, String>);

impl Copies {
    pub(super) fn add(&mut self, copy: &str, source: &str) {
        self.0.insert(copy.to_owned(), source.to_owned());
    }

    pub(super) fn holding(&self, cwd: &str) -> Option<InCopy> {
        self.0.iter().find_map(|(copy, source)| {
            let below = Path::new(cwd).strip_prefix(copy).ok()?;
            let there = if below.as_os_str().is_empty() {
                source.clone()
            } else {
                Path::new(source).join(below).to_str()?.to_owned()
            };
            Some(InCopy {
                source: there,
                settings: (settings_folder(source), Path::new(copy).join(SETTINGS)),
                folders: BTreeSet::from([copy.clone(), cwd.to_owned()]),
                trusted: false,
                reviewed: Map::new(),
            })
        })
    }
}

fn settings_folder(source: &str) -> PathBuf {
    let source = Path::new(source);
    main_checkout(source)
        .unwrap_or_else(|| source.to_owned())
        .join(SETTINGS)
}

fn main_checkout(worktree: &Path) -> Option<PathBuf> {
    let marker = worktree.join(".git");
    if !marker.is_file() {
        return None;
    }
    let marker = std::fs::read_to_string(marker).ok()?;
    let own = worktree.join(marker.strip_prefix("gitdir: ")?.trim_end());
    let own = own.canonicalize().ok()?;
    let main = own.parent().filter(|folder| folder.ends_with(".git/worktrees"))?;
    Some(main.parent()?.parent()?.to_owned())
}

#[derive(Clone, Debug)]
pub(super) struct InCopy {
    pub(super) source: String,
    settings: (PathBuf, PathBuf),
    folders: BTreeSet<String>,
    trusted: bool,
    reviewed: Map<String, Value>,
}

impl InCopy {
    pub(super) fn query(&self) -> Value {
        json!({"cwd":self.source,"includeLayers":true})
    }

    pub(super) fn follow(mut self, source: &Value) -> Result<Self, Failure> {
        let layers = source["layers"]
            .as_array()
            .ok_or("Codex did not say which project settings it follows. Check its version, then try again.")?;
        let mut project = layers
            .iter()
            .filter(|layer| layer["name"]["type"] == "project")
            .map(|layer| layer["disabledReason"].is_null())
            .peekable();
        self.trusted = project.peek().is_some() && project.all(|on| on);
        let (from, to) = &self.settings;
        let hooks = source["config"]["hooks"]["state"].as_object().into_iter().flatten();
        self.reviewed = hooks
            .filter_map(|(hook, state)| {
                let hook = to.join(Path::new(hook).strip_prefix(from).ok()?);
                Some((hook.to_str()?.to_owned(), state.clone()))
            })
            .collect();
        Ok(self)
    }

    pub(super) fn apply(&self, params: &mut Value) {
        let level = if self.trusted { "trusted" } else { "untrusted" };
        for folder in &self.folders {
            params["config"]["projects"][folder] = json!({"trust_level":level});
        }
        if !self.reviewed.is_empty() {
            params["config"]["hooks"] = json!({"state":self.reviewed});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COPY: &str = "/state/copies/c-1";

    fn copies() -> Copies {
        let mut copies = Copies::default();
        copies.add("/state/copies/c-10", "/work/Notes");
        copies.add(COPY, "/work/Book");
        copies
    }

    #[test]
    fn only_a_session_in_a_copy_looks_at_the_folder_it_came_from() {
        for (cwd, source) in [
            (COPY, "/work/Book"),
            ("/state/copies/c-1/parts/one", "/work/Book/parts/one"),
            ("/state/copies/c-10", "/work/Notes"),
        ] {
            let query = copies().holding(cwd).unwrap().query();
            assert_eq!(query, json!({"cwd":source,"includeLayers":true}));
        }
        for cwd in ["/work/Book", "/state/copies/c-2", "/state/copies", "/"] {
            assert!(copies().holding(cwd).is_none(), "{cwd}");
        }
    }

    #[test]
    fn a_copy_is_trusted_only_when_codex_follows_every_setting_of_the_project() {
        let layer = |on: bool| json!({"name":{"type":"project"},"disabledReason":(!on).then_some("Add it as a trusted project.")});
        for count in 0..4_u32 {
            for bits in 0..1_u32 << count {
                let on: Vec<bool> = (0..count).map(|at| bits & (1 << at) != 0).collect();
                let mut layers: Vec<Value> = on.iter().copied().map(layer).collect();
                layers.push(json!({"name":{"type":"user"},"disabledReason":null}));
                let inner = format!("{COPY}/parts");
                let copy = copies().holding(&inner).unwrap();
                let copy = copy.follow(&json!({ "layers": layers })).unwrap();
                let mut params = json!({"config":{"web_search":"disabled"}});
                copy.apply(&mut params);
                let level = if !on.is_empty() && !on.contains(&false) {
                    "trusted"
                } else {
                    "untrusted"
                };
                let folders = json!({COPY:{"trust_level":level},inner:{"trust_level":level}});
                let expected = json!({"config":{"web_search":"disabled","projects":folders}});
                assert_eq!(params, expected, "{on:?}");
            }
        }
        for unknown in [json!({}), json!({"layers":null}), json!({"layers":{}})] {
            assert!(copies().holding(COPY).unwrap().follow(&unknown).is_err(), "{unknown}");
        }
    }
    #[test]
    fn a_hook_reviewed_for_the_project_counts_as_reviewed_in_its_copy_and_no_other_does() {
        let state = |folder: &str, hash: &str| {
            (
                format!("{folder}/hooks.json:pre_tool_use:0:0"),
                json!({"trusted_hash":hash}),
            )
        };
        let hooks = Map::from_iter([
            state("/work/Book/.codex", "own"),
            state("/work/Book/parts/.codex", "part"),
            state("/work/Bookshelf/.codex", "neighbor"),
            state("/home/person/.codex", "person"),
            (
                "/work/Book/.codex/config.toml:stop:1:0".into(),
                json!({"enabled":false,"trusted_hash":"off"}),
            ),
        ]);
        let read = json!({"layers":[],"config":{"hooks":{"PreToolUse":[],"state":hooks}}});
        let mut params = json!({});
        copies()
            .holding(COPY)
            .unwrap()
            .follow(&read)
            .unwrap()
            .apply(&mut params);
        let hooks = json!({"state":{
            "/state/copies/c-1/.codex/hooks.json:pre_tool_use:0:0":{"trusted_hash":"own"},
            "/state/copies/c-1/.codex/config.toml:stop:1:0":{"enabled":false,"trusted_hash":"off"}
        }});
        assert_eq!(params["config"]["hooks"], hooks);
    }
}
