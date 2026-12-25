use crate::harness::Failure;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const TRUSTED: &str = "trusted";
const UNTRUSTED: &str = "untrusted";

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
                project: source.into(),
                copy: copy.into(),
                folders: BTreeSet::from([copy.clone(), cwd.to_owned()]),
                trust: Some(UNTRUSTED),
                guards: Vec::new(),
                starts_read_only: false,
                is_unchecked: false,
            })
        })
    }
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

fn level<'a>(projects: &'a Value, folder: &Path) -> Option<&'a str> {
    projects[folder.to_str()?]["trust_level"].as_str()
}

fn listed<'a>(projects: &'a Value, folder: &Path) -> Option<&'a str> {
    let root = folder.ancestors().find(|at| at.join(".git").exists());
    let main = root.and_then(main_checkout);
    let folders = [Some(folder), root, main.as_deref()];
    folders.into_iter().flatten().find_map(|at| level(projects, at))
}

fn hooks(answer: &Value) -> Result<impl Iterator<Item = &Value>, Failure> {
    let folder = &answer["data"][0]["hooks"];
    let hooks = folder.as_array().ok_or(
        "Codex did not say which hooks it runs, and one of them can limit it. Check its version, then try again.",
    )?;
    Ok(hooks
        .iter()
        .filter(|hook| hook["trustStatus"] == TRUSTED && hook["enabled"] == true))
}

#[derive(Clone, Debug)]
struct Guard {
    file: String,
    in_copy: Option<String>,
    hash: Value,
}

#[derive(Clone, Debug)]
pub(super) struct InCopy {
    pub(super) source: String,
    project: PathBuf,
    copy: PathBuf,
    folders: BTreeSet<String>,
    trust: Option<&'static str>,
    guards: Vec<Guard>,
    starts_read_only: bool,
    is_unchecked: bool,
}

impl InCopy {
    pub(super) fn query(&self) -> Value {
        json!({"cwd":self.source,"includeLayers":true})
    }

    pub(super) fn follow(mut self, source: &Value) -> Result<Self, Failure> {
        let layers = source["layers"]
            .as_array()
            .ok_or("Codex did not say which project settings it follows. Check its version, then try again.")?;
        let layers = layers.iter().filter(|layer| layer["name"]["type"] == "project");
        let (on, off): (Vec<_>, Vec<_>) = layers.partition(|layer| layer["disabledReason"].is_null());
        let projects = &source["config"]["projects"];
        let is_listed = |folder: &String| level(projects, Path::new(folder)).is_some();
        self.trust = match listed(projects, Path::new(&self.source)) {
            _ if !on.is_empty() && off.is_empty() => Some(TRUSTED),
            Some(TRUSTED) if off.is_empty() => Some(TRUSTED),
            None if on.is_empty() && !self.folders.iter().any(is_listed) => None,
            _ => Some(UNTRUSTED),
        };
        Ok(self)
    }

    pub(super) fn hooks_query(&self) -> Option<Value> {
        (self.trust == Some(TRUSTED)).then(|| json!({"cwds":[self.source]}))
    }

    pub(super) fn take_hooks(&mut self, answer: &Value) -> Result<(), Failure> {
        let main = main_checkout(&self.project);
        for hook in hooks(answer)?.filter(|hook| hook["source"] == "project") {
            let key = hook["key"].as_str().unwrap_or_default();
            let mut from = [Some(&self.project), main.as_ref()].into_iter().flatten();
            let below = from.find_map(|folder| Path::new(key).strip_prefix(folder).ok());
            let in_copy = below.and_then(|below| self.copy.join(below).to_str().map(str::to_owned));
            self.guards.push(Guard {
                file: hook["sourcePath"].as_str().unwrap_or(key).to_owned(),
                in_copy,
                hash: hook["currentHash"].clone(),
            });
        }
        Ok(())
    }

    pub(super) fn open(&mut self, params: &mut Value, starts: bool) {
        self.is_unchecked = true;
        self.starts_read_only = starts && self.trust.is_none() && params["sandbox"] != "read-only";
        if self.starts_read_only {
            params["sandbox"] = json!("read-only");
        }
        if let Some(level) = self.trust {
            for folder in &self.folders {
                params["config"]["projects"][folder] = json!({"trust_level":level});
            }
        }
        let reviewed = self.guards.iter().filter_map(|guard| {
            let key = guard.in_copy.clone()?;
            Some((key, json!({"trusted_hash":guard.hash})))
        });
        let reviewed: Map<_, _> = reviewed.collect();
        if !reviewed.is_empty() {
            params["config"]["hooks"] = json!({"state":reviewed});
        }
    }

    pub(super) fn starts_read_only(&self) -> bool {
        self.starts_read_only
    }

    pub(super) fn after_opening(&mut self, session: &str, policy: Value) -> Option<(&'static str, Value)> {
        if !std::mem::take(&mut self.is_unchecked) {
            return None;
        }
        if self.starts_read_only {
            let params = json!({"threadId":session,"sandboxPolicy":policy});
            return Some(("thread/settings/update", params));
        }
        (!self.guards.is_empty()).then(|| ("hooks/list", json!({"threadId":session})))
    }

    pub(super) fn check_hooks(&self, answer: &Value) -> Result<(), Failure> {
        if self.guards.is_empty() {
            return Ok(());
        }
        let running: BTreeSet<_> = hooks(answer)?
            .filter_map(|hook| Some((hook["key"].as_str()?, hook["currentHash"].as_str()?)))
            .collect();
        let runs = |guard: &&Guard| {
            let here = guard.in_copy.as_deref().zip(guard.hash.as_str());
            here.is_some_and(|here| running.contains(&here))
        };
        self.guards.iter().find(|guard| !runs(guard)).map_or(Ok(()), |guard| {
            Err(format!(
                "Codex runs a hook from {} in the project, but would not run it in this copy. The hook can limit what Codex may do. Work in the project folder instead.",
                guard.file
            )
            .into())
        })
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

    fn opened(copy: &mut InCopy, sandbox: &str, starts: bool) -> Value {
        let mut params = json!({"sandbox":sandbox,"config":{"web_search":"disabled"}});
        copy.open(&mut params, starts);
        params
    }

    #[test]
    fn a_copy_is_trusted_as_far_as_codex_trusts_the_project() {
        let layer = |on: bool| json!({"name":{"type":"project"},"disabledReason":(!on).then_some("Add it as a trusted project.")});
        let inner = format!("{COPY}/parts");
        let levels = [None, Some(TRUSTED), Some(UNTRUSTED)];
        for (count, bits) in (0..4_u32).flat_map(|count| (0..1_u32 << count).map(move |bits| (count, bits))) {
            for (project, own) in levels.iter().flat_map(|project| levels.map(|own| (*project, own))) {
                let on: Vec<bool> = (0..count).map(|at| bits & (1 << at) != 0).collect();
                let mut layers: Vec<Value> = on.iter().copied().map(layer).collect();
                layers.push(json!({"name":{"type":"user"},"disabledReason":null}));
                let projects = json!({"/work/Book/parts":{"trust_level":project},COPY:{"trust_level":own}});
                let read = json!({"layers":layers,"config":{"projects":projects}});
                let mut copy = copies().holding(&inner).unwrap().follow(&read).unwrap();
                let follows_all = !on.is_empty() && !on.contains(&false) || on.is_empty() && project == Some(TRUSTED);
                let says_nothing = project.is_none() && own.is_none() && !on.contains(&true);
                assert_eq!(copy.hooks_query().is_some(), follows_all);
                for (sandbox, starts) in [
                    ("workspace-write", true),
                    ("workspace-write", false),
                    ("read-only", true),
                ] {
                    let params = opened(&mut copy, sandbox, starts);
                    let held_back = says_nothing && starts && sandbox != "read-only";
                    assert_eq!(params["sandbox"], if held_back { "read-only" } else { sandbox });
                    assert_eq!(copy.starts_read_only(), held_back);
                    let mut config = json!({"web_search":"disabled"});
                    if !says_nothing {
                        let level = json!({"trust_level":if follows_all { TRUSTED } else { UNTRUSTED }});
                        config["projects"] = json!({COPY:level,&inner:level});
                    }
                    assert_eq!(params["config"], config, "{on:?} {project:?} {own:?}");
                    let widened = held_back.then(|| {
                        (
                            "thread/settings/update",
                            json!({"threadId":"s-1","sandboxPolicy":{"type":"wide"}}),
                        )
                    });
                    assert_eq!(copy.after_opening("s-1", json!({"type":"wide"})), widened);
                    assert_eq!(copy.after_opening("s-1", json!({"type":"wide"})), None);
                }
            }
        }
        for unknown in [json!({}), json!({"layers":null}), json!({"layers":{}})] {
            assert!(copies().holding(COPY).unwrap().follow(&unknown).is_err(), "{unknown}");
        }
    }

    fn hook(key: &str, hash: &str) -> Value {
        json!({"key":key,"sourcePath":key.split(':').next(),"source":"project","currentHash":hash,
            "trustStatus":"trusted","enabled":true})
    }

    fn with(mut hook: Value, field: &str, value: Value) -> Value {
        hook[field] = value;
        hook
    }

    fn listed_hooks(hooks: &[Value]) -> Value {
        json!({"data":[{"cwd":"/work/Book","hooks":hooks}]})
    }

    fn guarded(hooks: &[Value]) -> InCopy {
        let read = json!({"layers":[{"name":{"type":"project"}}],"config":{}});
        let mut copy = copies().holding(COPY).unwrap().follow(&read).unwrap();
        assert_eq!(copy.hooks_query(), Some(json!({"cwds":["/work/Book"]})));
        copy.take_hooks(&listed_hooks(hooks)).unwrap();
        copy
    }

    #[test]
    fn a_hook_codex_runs_in_the_project_counts_as_reviewed_in_its_copy_and_no_other_does() {
        const OWN: &str = "/work/Book/.codex/hooks.json:pre_tool_use:0:0";
        let mut copy = guarded(&[
            hook(OWN, "own"),
            hook("/work/Book/parts/.codex/config.toml:stop:1:0", "part"),
            with(
                hook("/work/Book/.codex/a:stop:0:0", "new"),
                "trustStatus",
                json!("untrusted"),
            ),
            with(
                hook("/work/Book/.codex/b:stop:0:0", "old"),
                "trustStatus",
                json!("modified"),
            ),
            with(hook("/work/Book/.codex/c:stop:0:0", "off"), "enabled", json!(false)),
            with(
                hook("/home/person/.codex/hooks.json:stop:0:0", "person"),
                "source",
                json!("user"),
            ),
        ]);
        let params = opened(&mut copy, "workspace-write", true);
        let state = json!({
            "/state/copies/c-1/.codex/hooks.json:pre_tool_use:0:0":{"trusted_hash":"own"},
            "/state/copies/c-1/parts/.codex/config.toml:stop:1:0":{"trusted_hash":"part"}
        });
        assert_eq!(params["config"]["hooks"], json!({ "state": state }));
        let query = json!({"threadId":"s-1"});
        assert_eq!(copy.after_opening("s-1", json!({})), Some(("hooks/list", query)));
        assert_eq!(copy.after_opening("s-1", json!({})), None);
    }

    #[test]
    fn a_copy_is_worked_in_only_while_every_hook_of_the_project_runs_there() {
        const OWN: &str = "/work/Book/.codex/hooks.json:pre_tool_use:0:0";
        const THERE: &str = "/state/copies/c-1/.codex/hooks.json:pre_tool_use:0:0";
        let copy = guarded(&[hook(OWN, "own")]);
        let other = hook("/state/copies/c-1/.codex/hooks.json:stop:0:0", "other");
        for runs in [vec![hook(THERE, "own")], vec![other.clone(), hook(THERE, "own")]] {
            copy.check_hooks(&listed_hooks(&runs)).unwrap();
        }
        for missing in [
            vec![],
            vec![other],
            vec![hook(OWN, "own")],
            vec![hook(THERE, "changed")],
            vec![with(hook(THERE, "own"), "trustStatus", json!("untrusted"))],
            vec![with(hook(THERE, "own"), "enabled", json!(false))],
        ] {
            let refused = copy.check_hooks(&listed_hooks(&missing)).unwrap_err().message;
            assert!(refused.contains("from /work/Book/.codex/hooks.json in"), "{refused}");
        }
        let elsewhere = guarded(&[hook("/work/.codex/hooks.json:stop:0:0", "above")]);
        let same = listed_hooks(&[hook("/work/.codex/hooks.json:stop:0:0", "above")]);
        assert!(elsewhere.check_hooks(&same).is_err());
        for unknown in [json!({}), json!({"data":[]}), json!({"data":[{"hooks":null}]})] {
            assert!(copy.check_hooks(&unknown).is_err(), "{unknown}");
            assert!(guarded(&[]).take_hooks(&unknown).is_err(), "{unknown}");
        }
    }
}
