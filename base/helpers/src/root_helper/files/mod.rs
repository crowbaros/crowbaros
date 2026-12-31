//! Files under `/etc` that one act as root changes: `system-copy apply`,
//! `system-copy undo`, and the records of both.
//!
//! The request carries both sides of every file, and the root helper never
//! opens the copy they came from. Every file is checked before the first is
//! touched, once before the ask and again after the yes, so a file that is
//! not as expected leaves the whole system as it is. After that the act runs
//! to its end even if its caller goes. Where it is cut short, each file is
//! what it was or what it becomes, and its record says which.

mod edits;
mod lines;
mod records;
#[cfg(test)]
mod tests;
mod tree;
mod words;

use super::quote::quote_word;
use crowbar_ipc::root_helper::{
    ARG_CHANGES, ARG_DELEGATED_COPY, ARG_RECORD, AppliedChanges, AppliedFileState, AppliedRecords, AppliedState,
    AskAct, CallerIdentity, RootErrorCode, SystemCopyEdit,
};
use edits::{Edit, checked, recorded};
use records::{Kept, Records};
use serde_json::Value;
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) use tree::Tree;

type Refusal = (RootErrorCode, String);

const RECORDS: &str = "/var/lib/crowbar-root-helper/applied";

/// One act that changes files, as its ask shows it and as it is carried out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FilesAct {
    delegated_copy: Option<String>,
    pending_record: Option<String>,
    edits: Vec<Edit>,
    /// The record this takes back, for an undo.
    undoes: Option<String>,
    /// What the undo leaves alone, since something else changed it.
    left: Vec<String>,
    asked_by: CallerIdentity,
}

impl FilesAct {
    pub(super) fn words(&self) -> AskAct {
        words::ask(
            &self.edits,
            self.undoes.is_some(),
            &self.left,
            self.delegated_copy.as_deref(),
        )
    }

    pub(super) fn audit_label(&self) -> &'static str {
        match self.undoes {
            None => "act:system-copy.apply",
            Some(_) => "act:system-copy.undo",
        }
    }
}

/// Where the files are, and where the records of what was changed are kept.
#[derive(Clone, Debug)]
pub(super) struct Files {
    tree: Tree,
    records: Records,
    running: Arc<AtomicBool>,
}

/// Says that an act is under way until it is dropped.
struct Running<'a>(&'a AtomicBool);

impl<'a> Running<'a> {
    fn begin(running: &'a AtomicBool) -> Self {
        running.store(true, Ordering::SeqCst);
        Self(running)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Write,
    Place,
    Settle,
    Note,
}

const STEPS: [Step; 4] = [Step::Write, Step::Place, Step::Settle, Step::Note];

fn one_argument(args: &Value, name: &str) -> Result<Value, Refusal> {
    args.as_object()
        .filter(|args| args.len() == 1)
        .and_then(|args| args.get(name))
        .cloned()
        .ok_or_else(|| {
            (
                RootErrorCode::InvalidInput,
                format!("This act takes '{name}' and nothing else."),
            )
        })
}

fn listed<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    paths.into_iter().map(quote_word).collect::<Vec<_>>().join(", ")
}

impl Files {
    /// This machine's own.
    pub(super) fn of_the_system() -> Self {
        Self {
            tree: Tree {
                root: "/".into(),
                owner: (0, 0),
            },
            records: Records {
                folder: RECORDS.into(),
                owner: 0,
            },
            running: Arc::default(),
        }
    }

    /// A stand-in in `folder`: the files in `root`, and the records in
    /// `records`, all owned by whoever runs the test.
    #[cfg(test)]
    pub(super) fn under(folder: &std::path::Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        let owner = std::fs::metadata(folder).map_or((0, 0), |meta| (meta.uid(), meta.gid()));
        Self {
            tree: Tree {
                root: folder.join("root"),
                owner,
            },
            records: Records {
                folder: folder.join("state/records"),
                owner: owner.0,
            },
            running: Arc::default(),
        }
    }

    /// The act `system-copy apply` asks for with `args`, if every file is
    /// what it expects. Its files are in the order of their paths, whatever
    /// order the caller gave.
    pub(super) fn apply(&self, args: &Value, asked_by: &CallerIdentity) -> Result<FilesAct, Refusal> {
        let mut args = args.clone();
        let delegated_copy = args
            .as_object_mut()
            .and_then(|fields| fields.remove(ARG_DELEGATED_COPY))
            .map(|id| {
                id.as_str()
                    .filter(|id| crowbar_ipc::root_helper::is_valid_system_copy(id))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        (
                            RootErrorCode::InvalidInput,
                            "Give the ID of the delegated system copy.".into(),
                        )
                    })
            })
            .transpose()?;
        let mut changes: Vec<SystemCopyEdit> =
            serde_json::from_value(one_argument(&args, ARG_CHANGES)?).map_err(|error| {
                (
                    RootErrorCode::InvalidInput,
                    format!("'{ARG_CHANGES}' is not a list of file changes: {error}"),
                )
            })?;
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        let act = FilesAct {
            delegated_copy,
            pending_record: None,
            edits: checked(changes)?,
            undoes: None,
            left: Vec::new(),
            asked_by: asked_by.clone(),
        };
        self.check(&act)?;
        Ok(act)
    }

    /// The act `system-copy undo` asks for with `args`: the way back for each
    /// file that is still as the record's act left it.
    pub(super) fn undo(&self, args: &Value, asked_by: &CallerIdentity) -> Result<FilesAct, Refusal> {
        let record = one_argument(args, ARG_RECORD)?;
        let record = record.as_str().unwrap_or_default();
        let kept = self.as_it_stands(self.records.load(record)?, false);
        if kept.state() == AppliedState::Applying {
            return Err((
                RootErrorCode::Conflict,
                format!("{record} is still being applied. Undo it once it has ended."),
            ));
        }
        let (mut back, mut left, mut again) = (Vec::new(), Vec::new(), Vec::new());
        for file in &kept.files {
            let edit = recorded(&file.change)?;
            let took_effect = matches!(file.state, AppliedFileState::Applied | AppliedFileState::ChangedSince);
            if file.state == AppliedFileState::Undone && self.tree.holds(&edit.path, edit.after.as_ref()) {
                again.push(edit.path);
                continue;
            }
            if !took_effect || self.tree.holds(&edit.path, edit.before.as_ref()) {
                continue;
            }
            if self.tree.holds(&edit.path, edit.after.as_ref()) {
                back.push(Edit {
                    path: edit.path,
                    before: edit.after,
                    after: edit.before,
                });
            } else {
                left.push(edit.path);
            }
        }
        if back.is_empty() {
            let named = |paths: &[String]| listed(paths.iter().map(String::as_str));
            let mut why = Vec::new();
            if !left.is_empty() {
                why.push(format!("Something else changed these since: {}.", named(&left)));
            }
            if !again.is_empty() {
                why.push(format!(
                    "These were taken back and have the change again: {}. If a newer record applied it, undo that one. List them with: crowbar system-copy applied",
                    named(&again)
                ));
            }
            if why.is_empty() {
                why.push("What it changed was already taken back, or never took effect.".to_owned());
            }
            let why = why.join(" ");
            return Err((RootErrorCode::Conflict, format!("Nothing to undo in {record}. {why}")));
        }
        left.append(&mut again);
        left.sort();
        Ok(FilesAct {
            delegated_copy: None,
            pending_record: None,
            edits: checked(back.iter().map(Edit::written).collect())?,
            undoes: Some(record.to_owned()),
            left,
            asked_by: asked_by.clone(),
        })
    }

    fn check(&self, act: &FilesAct) -> Result<(), Refusal> {
        let advice = match act.undoes {
            None => "If the system changed since the copy was made, make a new copy.",
            Some(_) => "Ask for the undo again.",
        };
        let stale: Vec<&str> = act
            .edits
            .iter()
            .filter(|edit| !self.tree.holds(&edit.path, edit.before.as_ref()))
            .map(|edit| edit.path.as_str())
            .collect();
        if stale.is_empty() {
            return Ok(());
        }
        Err((
            RootErrorCode::Conflict,
            format!(
                "Nothing changed. These are not what the change expects, or cannot be changed: {}. {advice}",
                listed(stale)
            ),
        ))
    }

    fn step(&self, step: Step, index: usize, edit: &Edit, kept: &mut Kept) -> io::Result<()> {
        let temporary = kept.temporary(index);
        match step {
            Step::Write => self.tree.write(edit, &temporary),
            Step::Place => self.tree.place(edit, &temporary),
            Step::Settle => self.tree.settle(&edit.path, &temporary),
            Step::Note => {
                kept.files[index].state = AppliedFileState::Applied;
                self.records.save(kept)
            }
        }
    }

    pub(super) fn confirm_selection(
        &self,
        act: &mut FilesAct,
        current: &mut dyn FnMut(String) -> bool,
    ) -> Result<(), Refusal> {
        if act.delegated_copy.is_some() {
            let record = self.records.next_id()?;
            if !current(record.clone()) {
                return Err((
                    RootErrorCode::Conflict,
                    "The selection or the delegate’s access could not be confirmed. No files changed.".into(),
                ));
            }
            act.pending_record = Some(record);
        }
        Ok(())
    }

    /// Carries out an act the person said yes to, while no other act runs.
    pub(super) fn run(&self, act: &FilesAct) -> Result<AppliedChanges, Refusal> {
        if act.delegated_copy.is_some() && act.pending_record.is_none() {
            return Err((
                RootErrorCode::Conflict,
                "The selection was not confirmed. No files changed.".into(),
            ));
        }
        self.check(act)?;
        if let Some(undone) = &act.undoes
            && let Ok(mut kept) = self.records.load(undone)
            && kept.state() == AppliedState::Applying
        {
            self.look_again(&mut kept)?;
        }
        let _running = Running::begin(&self.running);
        let mut kept = self.records.begin(act, &self.tree).map_err(|(code, message)| {
            if act.delegated_copy.is_none() {
                (code, message)
            } else {
                let why = message.strip_prefix("Nothing changed. ").unwrap_or(&message);
                (RootErrorCode::NotApplied, format!("Nothing changed. {why}"))
            }
        })?;
        let mut steps = act
            .edits
            .iter()
            .enumerate()
            .flat_map(|edit| STEPS.map(|step| (edit, step)));
        let ended = steps
            .try_for_each(|((index, edit), step)| {
                self.step(step, index, edit, &mut kept).map_err(|error| (edit, error))
            })
            .map_err(|(edit, error)| {
                let unsaved = self.look_again(&mut kept).err().map(|(_, message)| message);
                cut_short(&kept, &edit.path, &error, unsaved)
            });
        if let Some(undone) = &act.undoes {
            self.note_undone(undone);
        }
        ended?;
        Ok(AppliedChanges {
            record: kept.record,
            changed: act.edits.iter().map(|edit| edit.path.clone()).collect(),
            left: act.left.clone(),
        })
    }

    /// Removes the temporary files of an act that was cut short, and has its
    /// record say what each file is now.
    fn look_again(&self, kept: &mut Kept) -> Result<(), Refusal> {
        for (index, file) in kept.files.iter().enumerate() {
            let _ = self.tree.settle(&file.change.path, &kept.temporary(index));
        }
        kept.compare(&self.tree)?;
        self.records.save(kept).map_err(|error| {
            (
                RootErrorCode::IoError,
                format!("The record {} could not be saved: {error}.", kept.record),
            )
        })
    }

    /// `kept`, with what each file is now if its act, or the one that has
    /// `undone` it, ended and could not say so.
    fn as_it_stands(&self, mut kept: Kept, undone: bool) -> Kept {
        if (undone || kept.state() == AppliedState::Applying) && !self.running.load(Ordering::SeqCst) {
            let _ = kept.compare(&self.tree);
        }
        kept
    }

    fn note_undone(&self, record: &str) {
        let noted = self
            .records
            .load(record)
            .and_then(|mut kept| self.look_again(&mut kept));
        if let Err((_, message)) = noted {
            println!("ROOT_HELPER caller=none op=system-copy.record outcome=error detail={message}");
        }
    }

    /// Settles what the last run of the root helper left unfinished. It says
    /// what took effect and neither goes on with it nor takes it back.
    pub(super) fn recover(&self) {
        let log = |record: &str, outcome: &str| {
            println!("ROOT_HELPER caller=none op=system-copy.recover record={record} outcome={outcome}");
        };
        if let Err(error) = self.records.clear_unnamed() {
            log("none", &format!("error:{error}"));
        }
        let every = self.records.every().unwrap_or_else(|(_, message)| {
            log("none", &format!("error:{message}"));
            Vec::new()
        });
        let named: BTreeSet<String> = every.iter().map(|kept| kept.record.clone()).collect();
        for mut kept in every {
            if kept.state() == AppliedState::Applying {
                match self.look_again(&mut kept) {
                    Ok(()) => log(&kept.record, &format!("{:?}", kept.state()).to_lowercase()),
                    Err((_, message)) => log(&kept.record, &format!("error:{message}")),
                }
            }
            if let Some(undone) = kept.undoes.filter(|undone| named.contains(undone)) {
                self.note_undone(&undone);
            }
        }
    }

    /// The records, newest first, without the text of any file.
    pub(super) fn applied(&self) -> Result<AppliedRecords, Refusal> {
        let every = self.records.every()?;
        let undone: BTreeSet<String> = every.iter().filter_map(|kept| kept.undoes.clone()).collect();
        let records = every
            .into_iter()
            .map(|kept| {
                let undone = undone.contains(&kept.record);
                self.as_it_stands(kept, undone).told()
            })
            .collect();
        Ok(AppliedRecords { records })
    }
}

fn cut_short(kept: &Kept, at: &str, error: &io::Error, unsaved: Option<String>) -> Refusal {
    let in_state = |wanted: &[AppliedFileState]| {
        listed(
            kept.files
                .iter()
                .filter(|file| wanted.contains(&file.state))
                .map(|file| file.change.path.as_str()),
        )
    };
    let changed = in_state(&[AppliedFileState::Applied]);
    let not_changed = in_state(&[AppliedFileState::NotApplied, AppliedFileState::Waiting]);
    let by_others = in_state(&[AppliedFileState::ChangedSince]);
    let said = [
        ("Changed", &changed),
        ("Not changed", &not_changed),
        ("Changed by something else", &by_others),
    ]
    .into_iter()
    .filter(|(_, paths)| !paths.is_empty())
    .map(|(what, paths)| format!("{what}: {paths}."));
    let (nothing, back) = if changed.is_empty() {
        (Some("Nothing changed.".to_owned()), None)
    } else {
        let undo = format!("Take back what changed with: crowbar system-copy undo {}", kept.record);
        (None, Some(undo))
    };
    let message: Vec<String> = std::iter::once(format!("Stopped at {}: {error}.", quote_word(at)))
        .chain(nothing)
        .chain(said)
        .chain(unsaved)
        .chain(back)
        .collect();
    (RootErrorCode::IoError, message.join(" "))
}
