use super::{
    Call, HashMap, ImportedAct, ImportedSubagent, MAX_HELPER_FILES, Path, PendingTurn, Replay, strip_share_fences,
    usable_task_title,
};
use crate::claude::workflow::{Change, snapshot};

impl<'a> Replay<'a> {
    pub(super) fn load_workflows(
        &mut self,
        root: &Path,
        dir: &Path,
        remaining: &mut u64,
        children: &mut HashMap<String, Self>,
    ) {
        if self.workflows.by_call.is_empty() {
            return;
        }
        let mut folders = MAX_HELPER_FILES;
        for turn in &mut self.turns {
            let mut rows = Vec::new();
            for group in std::mem::take(&mut turn.turn.subagents) {
                rows.push(group);
                let group = rows.last_mut().unwrap();
                let Some(run) = self.workflows.agent(&group.harness_session_id) else {
                    continue;
                };
                if *remaining == 0 || folders == 0 || children.len() >= MAX_HELPER_FILES {
                    continue;
                }
                folders -= 1;
                let changes = snapshot(
                    root,
                    self.home,
                    self.session,
                    dir.join("workflows").join(run),
                    remaining,
                );
                let mut readers: Vec<ImportedSubagent> = Vec::new();
                let mut index = HashMap::new();
                for (id, change) in changes {
                    if let Change::Started(label) = change {
                        if children.len() == MAX_HELPER_FILES {
                            continue;
                        }
                        let key = format!("claude-reader-{run}-{id}");
                        let mut child = Replay::new(self.home, self.session);
                        child.turns.push(PendingTurn::default());
                        child.private.push(id.clone());
                        children.insert(key.clone(), child);
                        let title =
                            usable_task_title(Some(&label)).unwrap_or_else(|| format!("Reader {}", readers.len() + 1));
                        index.insert(id, readers.len());
                        readers.push(ImportedSubagent {
                            parent: Some(group.harness_session_id.clone()),
                            harness_session_id: key,
                            title: strip_share_fences(&title),
                            state: "interrupted".into(),
                            at: group.at,
                            after_acts: group.after_acts,
                            ..Default::default()
                        });
                    } else if let Some(&offset) = index.get(&id) {
                        let sub = &mut readers[offset];
                        if let Some(child) = children.get_mut(&sub.harness_session_id) {
                            child.reader_change(sub, change);
                        }
                    }
                }
                if !readers.is_empty() && readers.iter().all(|sub| sub.state != "interrupted") {
                    group.state = "done".into();
                }
                rows.extend(readers);
            }
            turn.turn.subagents = rows;
        }
    }

    fn reader_change(&mut self, sub: &mut ImportedSubagent, change: Change) {
        let pending = &mut self.turns[0];
        match change {
            Change::Started(_) => {}
            Change::Message { role: "prompt", text } => sub.prompt = Some(text),
            Change::Message { text, .. } => pending.blocks.push(text),
            Change::Act {
                call,
                kind,
                title,
                state,
                detail,
            } => {
                let acts = &mut pending.turn.acts;
                if let (Some(kind), Some(title)) = (kind, title) {
                    self.calls.insert(call.clone(), Call::Act(0, acts.len(), false));
                    acts.push(ImportedAct {
                        harness_call_id: call,
                        kind: kind.into(),
                        title,
                        state: "interrupted".into(),
                        detail,
                        at: Some(pending.blocks.len() as u64),
                    });
                } else if let Some(&Call::Act(_, i, _)) = self.calls.get(&call) {
                    acts[i].state = state.into();
                    if detail.is_some() {
                        acts[i].detail = detail;
                    }
                }
            }
            Change::Ended { state, result } => {
                sub.state = state.into();
                if let Some(result) = result {
                    sub.answer = strip_share_fences(&result);
                }
            }
        }
    }
}
