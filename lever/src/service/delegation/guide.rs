use super::super::thread_access::has_full_access;
use super::{Service, evidence_json};
use crate::handoff::{DelegateGuide, GivesWork};
use crate::store::{NoteInput, PrerequisiteResult, TaskFiles};
use crowbar_protocol::lever::{
    AccessMode, DelegateAccess, HarnessKind, Review, TaskSummary, full_mode_name, mode_can_write,
};

const FULL: &str = "You have the parent’s access: files, commands, network and the tools this harness has.";
const NO_CHANGES: &str = " You can’t change files.";
const ASKS: &str = " The person may be asked before an action.";
const OFFLINE: &str =
    " Commands have no network access. A failed connection or host lookup is this limit, not a fault.";

fn limited_access(access: DelegateAccess) -> &'static str {
    match access {
        DelegateAccess::Commands => {
            "You can read files and run commands that change nothing. Commands have no network access and can’t write, \
             not even temporary files. A failed connection, host lookup or build is this limit, not a fault."
        }
        DelegateAccess::CommandsWithScratch => {
            "You can read files and run commands offline. The project is read-only. Write temporary files in $TMPDIR. \
             A failed connection or host lookup is this limit, not a fault."
        }
        DelegateAccess::FilesOnly | DelegateAccess::Parent => {
            "You can read files. You can’t run commands or change anything."
        }
    }
}

fn ordinary_access(kind: HarnessKind, mode: &str, parent: Option<&str>) -> String {
    if has_full_access(kind, mode) {
        if parent.is_some_and(crate::factory::is_auto) {
            return "You have Full access without review. The parent’s permission applies only to its own delegates."
                .to_owned();
        }
        return FULL.to_owned();
    }
    let name = full_mode_name(mode);
    let mut text =
        if parent == Some(mode) || crate::factory::is_auto(mode) && parent.is_some_and(crate::factory::is_auto) {
            format!("You have the parent’s access, {name}.")
        } else {
            format!("Your access is {name}, which is less than the parent’s.")
        };
    let configured = AccessMode::parse(mode);
    if !mode_can_write(mode) {
        text.push_str(NO_CHANGES);
    } else if configured.is_none_or(|mode| mode.review != Review::Never) {
        text.push_str(ASKS);
    }
    if configured.is_some_and(|mode| !mode.network) {
        text.push_str(OFFLINE);
    }
    text
}

#[derive(serde::Serialize)]
struct Before {
    task: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
    instance: String,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    copy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<TaskFiles>,
}

impl Service {
    fn gives_work(&self, child: &str, task: &TaskSummary) -> GivesWork {
        let known = |instance| self.callers_unknown(Some(child), instance).is_none();
        if !self.may_have_delegates(child) {
            GivesWork::ReadOnly
        } else if !self.may_delegate(child) {
            GivesWork::LastLevel(self.branch_limits().levels)
        } else if task.access.limited() || self.instance_config(&task.instance).is_some_and(known) {
            GivesWork::Yes
        } else {
            GivesWork::NoCaller
        }
    }

    fn work_before(&self, task: &str, inputs: &mut Vec<NoteInput>) -> Result<Option<(String, bool)>, String> {
        let record = self.recorded();
        let mut work = Vec::new();
        for PrerequisiteResult {
            note_input,
            task,
            answer,
            note,
            truncated,
        } in record.prerequisite_results(task)?
        {
            let files = match task.child.as_ref().filter(|_| !task.access.limited()) {
                Some(child) => Some(record.files_of_whole_task(&task.id, child)?),
                None => None,
            };
            inputs.extend(note_input);
            work.push(Before {
                task: task.id,
                purpose: task.purpose,
                instance: task.instance,
                model: task.model,
                answer,
                note,
                truncated,
                copy: task.copy.and_then(|copy| Some(copy.made?.copy_path)),
                files,
            });
        }
        if work.is_empty() {
            return Ok(None);
        }
        let in_copies = work.iter().any(|before| before.copy.is_some());
        Ok(Some((evidence_json(&work)?, in_copies)))
    }

    pub(in crate::service) fn delegate_guide(
        &self,
        child: &str,
        turn: u64,
    ) -> Result<(Option<String>, Vec<NoteInput>), String> {
        let record = self.recorded();
        let Some((parent, task)) = record
            .task_for_child(child)?
            .filter(|(_, task)| task.child.as_ref().is_some_and(|child| child.turn == turn))
        else {
            return Ok((None, Vec::new()));
        };
        let limited = task.access.limited();
        let access = if let Some(copy) = &task.system_copy {
            let id = copy.id.as_deref().ok_or("The system copy is unavailable.")?;
            format!(
                "Your system experiment belongs in your disposable system copy {id}. Your session can only read the original. \
                Use system_copy_run with id {id} and argv to run commands as root offline inside the copy. \
                Use system_copy_changes with that id to review the files. If the brief calls for applying files, \
                use system_copy_apply with that id, the current digest and only the selected paths. \
                Only the person can approve the protected ask. Respect a refusal. Stop if the copy is unavailable. \
                Report what changed in the copy, what was applied, its recovery record and any uncertainty. The copy stays for review."
            )
        } else if limited {
            limited_access(task.access).to_owned()
        } else {
            let kind = self
                .instance_config(&task.instance)
                .ok_or("There is no such harness.")?
                .kind;
            let above = record.meta(&parent)?.map(|meta| self.access_now(&parent, &meta.mode));
            ordinary_access(kind, &task.mode, above.as_deref())
        };
        let expected = if limited {
            Vec::new()
        } else {
            record.task_files(child, turn)?.expected
        };
        let mut inputs = Vec::new();
        let after = self.work_before(&task.id, &mut inputs)?;
        let writes = !limited && mode_can_write(&task.mode);
        let first = !record.briefed_before(child, turn)?;
        let own_copy = self.told_of_its_copy(child, first, writes)?;
        let guide = DelegateGuide {
            system_copy: task.system_copy.is_some(),
            parent: &parent,
            limits: self.work_limits(child, turn)?.prompt(true),
            access: &access,
            expected: &expected,
            writes,
            own_copy: own_copy.as_deref(),
            acts: !limited,
            messages: record.exchanges_messages(&task.group)?,
            gives_work: self.gives_work(child, &task),
            after: after.as_ref().map(|(work, in_copies)| (work.as_str(), *in_copies)),
        }
        .text();
        Ok((Some(guide), inputs))
    }
}

#[cfg(test)]
mod tests {
    use super::{limited_access, ordinary_access};
    use crowbar_protocol::lever::{DelegateAccess, HarnessKind};

    #[test]
    fn a_delegate_is_told_the_limit_it_works_under() {
        let told = |kind, mode, parent| ordinary_access(kind, mode, Some(parent));
        let full = told(HarnessKind::ClaudeCode, "full-access", "unrestricted");
        assert!(full.contains("network and the tools"), "{full}");
        assert_eq!(full, told(HarnessKind::Codex, "unrestricted", "full-access"));
        let asks = told(HarnessKind::ClaudeCode, "ask-first", "ask-first");
        assert!(asks.starts_with("You have the parent’s access, Ask first."), "{asks}");
        assert!(asks.contains("may be asked") && !asks.contains("network"), "{asks}");
        let less = told(HarnessKind::ClaudeCode, "ask-first", "full-access");
        assert!(less.contains("Ask first, which is less than the parent’s."), "{less}");
        let offline = told(HarnessKind::Codex, "workspace-write+never", "workspace-write+never");
        assert!(
            offline.contains("no network access") && !offline.contains("may be asked"),
            "{offline}"
        );
        let online = told(HarnessKind::Codex, "workspace-write+network", "workspace-write+network");
        assert!(
            online.contains("may be asked") && !online.contains("no network"),
            "{online}"
        );
        for (kind, mode) in [
            (HarnessKind::ClaudeCode, "plan"),
            (HarnessKind::Codex, "read-only+never"),
        ] {
            let reads = told(kind, mode, mode);
            assert!(
                reads.contains("can’t change files") && !reads.contains("may be asked"),
                "{reads}"
            );
        }
    }

    #[test]
    fn each_read_only_delegate_is_told_which_commands_it_can_run() {
        for (access, commands, scratch) in [
            (DelegateAccess::FilesOnly, false, false),
            (DelegateAccess::Commands, true, false),
            (DelegateAccess::CommandsWithScratch, true, true),
        ] {
            let told = limited_access(access);
            assert_eq!(
                told.contains("run commands") && !told.contains("can’t run"),
                commands,
                "{told}"
            );
            assert_eq!(told.contains("$TMPDIR"), scratch, "{told}");
            assert_eq!(told.contains("this limit, not a fault"), commands, "{told}");
        }
    }
}
