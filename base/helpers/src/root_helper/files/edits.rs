//! What a caller asks to change, held to the root helper's own rules.

use super::Refusal;
use super::lines::{self, ChangedLine, MAX_SHOWN, SHOWN_WIDTH};
use crowbar_ipc::root_helper::{
    AppliedFileRule, MAX_APPLIED_BYTES, MAX_APPLIED_FILES, RootErrorCode, SystemCopyEdit, SystemCopyFile, applied_mode,
    applied_path, applied_text,
};
use std::collections::BTreeSet;

/// One side of a file that root owns: its permissions and all it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Held {
    pub(super) mode: u32,
    pub(super) text: String,
}

/// A change to one file that may be asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Edit {
    pub(super) path: String,
    pub(super) before: Option<Held>,
    pub(super) after: Option<Held>,
}

impl Edit {
    /// The change as a request and a record write it.
    pub(super) fn written(&self) -> SystemCopyEdit {
        let side = |held: &Option<Held>| {
            held.as_ref().map(|held| SystemCopyFile {
                mode: format!("{:04o}", held.mode),
                text: held.text.clone(),
            })
        };
        SystemCopyEdit {
            path: self.path.clone(),
            before: side(&self.before),
            after: side(&self.after),
        }
    }

    fn bytes(&self) -> usize {
        [&self.before, &self.after]
            .into_iter()
            .flatten()
            .map(|held| held.text.len())
            .sum()
    }
}

fn invalid(message: String) -> Refusal {
    (RootErrorCode::InvalidInput, message)
}

fn refused(path: &str, rule: AppliedFileRule) -> Refusal {
    let code = match rule {
        AppliedFileRule::Protected => RootErrorCode::PermissionDenied,
        _ => RootErrorCode::InvalidInput,
    };
    (
        code,
        format!("{} cannot be changed. {}", path.escape_debug(), rule.text()),
    )
}

fn octal(mode: &str) -> Option<u32> {
    (mode.len() == 4 && mode.bytes().all(|b| (b'0'..=b'7').contains(&b)))
        .then(|| u32::from_str_radix(mode, 8).ok())
        .flatten()
}

fn side(file: SystemCopyFile) -> Result<Held, AppliedFileRule> {
    let mode = octal(&file.mode).ok_or(AppliedFileRule::Mode)?;
    applied_mode(mode)?;
    applied_text(&file.text)?;
    Ok(Held { mode, text: file.text })
}

fn edit(change: SystemCopyEdit) -> Result<Edit, Refusal> {
    let path = change.path;
    let rule = |rule| refused(&path, rule);
    applied_path(&path).map_err(rule)?;
    let before = change.before.map(side).transpose().map_err(rule)?;
    let after = change.after.map(side).transpose().map_err(rule)?;
    if before == after {
        return Err(invalid(format!("The change to {path} changes nothing.")));
    }
    Ok(Edit { path, before, after })
}

/// The change a record holds, whatever today's rules say of it. It is for
/// comparing, and has to pass [`checked`] before an ask.
pub(super) fn recorded(change: &SystemCopyEdit) -> Result<Edit, Refusal> {
    let side = |file: &SystemCopyFile| {
        let mode = octal(&file.mode).ok_or_else(|| {
            let message = format!("The record of {} cannot be read.", change.path.escape_debug());
            (RootErrorCode::IoError, message)
        })?;
        let text = file.text.clone();
        Ok(Held { mode, text })
    };
    Ok(Edit {
        path: change.path.clone(),
        before: change.before.as_ref().map(side).transpose()?,
        after: change.after.as_ref().map(side).transpose()?,
    })
}

/// The changes an ask may show, or why not. Nothing here looks at the system.
pub(super) fn checked(changes: Vec<SystemCopyEdit>) -> Result<Vec<Edit>, Refusal> {
    if changes.is_empty() || changes.len() > MAX_APPLIED_FILES {
        return Err(invalid(format!(
            "Between 1 and {MAX_APPLIED_FILES} files can be changed at once."
        )));
    }
    let edits = changes.into_iter().map(edit).collect::<Result<Vec<_>, _>>()?;
    let paths: BTreeSet<&str> = edits.iter().map(|edit| edit.path.as_str()).collect();
    if paths.len() < edits.len() {
        return Err(invalid("Each file can be named once.".into()));
    }
    if edits.iter().map(Edit::bytes).sum::<usize>() > MAX_APPLIED_BYTES {
        return Err(invalid(format!(
            "The files hold more than {} KiB together, before and after. Choose fewer files.",
            MAX_APPLIED_BYTES >> 10
        )));
    }
    let shown = edits.iter().try_fold(0, |shown, edit| {
        let lines = lines::changed(edit.text_before(), edit.text_after(), MAX_SHOWN)?;
        let shown = shown + lines.iter().map(ChangedLine::room).sum::<usize>();
        (shown <= MAX_SHOWN).then_some(shown)
    });
    if shown.is_none() {
        return Err(invalid(format!(
            "More than {MAX_SHOWN} lines change, and an ask shows no more than that. A long line counts once for each {SHOWN_WIDTH} characters. Choose fewer files or make a smaller change."
        )));
    }
    Ok(edits)
}

impl Edit {
    pub(super) fn text_before(&self) -> &str {
        self.before.as_ref().map_or("", |held| &held.text)
    }

    pub(super) fn text_after(&self) -> &str {
        self.after.as_ref().map_or("", |held| &held.text)
    }
}
