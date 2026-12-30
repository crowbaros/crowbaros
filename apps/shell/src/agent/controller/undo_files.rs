use super::{AgentEffect, AgentState, ChangeRead, FocusTarget, OpenChanges, UndoAction, UndoView, Unfolded};
use crate::agent::types::{AgentCommand, FileRequest, FileResult};
use crowbar_protocol::lever::{PreviewRecoveryPoint, RecoveryScope};
use std::sync::Arc;

impl OpenChanges {
    pub(crate) fn applying(&self) -> bool {
        matches!(self.undo, Some(UndoView::Waiting { applying: true, .. }))
    }

    fn select(&self, state: &AgentState, scope: &RecoveryScope) -> bool {
        match (&self.undo, scope) {
            (Some(UndoView::Choosing), RecoveryScope::Turn | RecoveryScope::Thread) => true,
            (Some(UndoView::Choosing), RecoveryScope::Task { task }) => state
                .tasks()
                .any(|row| row.id == *task && row.child.is_some() && !row.state.is_active()),
            (Some(UndoView::Choosing), RecoveryScope::Group { group }) => {
                let mut tasks = state.tasks().filter(|row| row.group == *group);
                tasks.clone().any(|row| row.child.is_some()) && tasks.all(|row| !row.state.is_active())
            }
            (Some(UndoView::Choosing), RecoveryScope::Change { path, line: None }) => {
                matches!(&self.files, ChangeRead::Ready(files) if files.iter().any(|file| file.path == *path))
            }
            (Some(UndoView::Preview(preview)), RecoveryScope::Change { path, line: Some(line) }) => {
                matches!(&preview.scope, RecoveryScope::Change { path: selected, line: None } if selected == path)
                    && preview.restore.is_none()
                    && preview
                        .files
                        .iter()
                        .any(|file| file.path == *path && file.lines.contains(line))
            }
            _ => false,
        }
    }

    fn target(&self, scope: RecoveryScope, restore: Option<String>) -> PreviewRecoveryPoint {
        PreviewRecoveryPoint {
            thread: self.thread.clone(),
            turn: if scope.needs_turn() { self.turn } else { 0 },
            scope,
            restore,
        }
    }

    fn request(&self, state: &AgentState, action: UndoAction) -> Option<FileRequest> {
        let target = match (&self.undo, action) {
            (_, UndoAction::Select(scope)) if self.select(state, &scope) => self.target(scope, None),
            (Some(UndoView::Preview(preview)), UndoAction::TakeBack(id))
                if preview
                    .restores
                    .iter()
                    .any(|record| record.id == id && record.files > 0) =>
            {
                self.target(preview.scope.clone(), Some(id))
            }
            (Some(UndoView::Done(done)), UndoAction::TakeBack(id)) if done.restore.as_ref() == Some(&id) => {
                self.target(done.scope.clone(), Some(id))
            }
            (Some(UndoView::Preview(preview)), UndoAction::Apply(digest))
                if preview.digest == digest && preview.can_restore() =>
            {
                return Some(FileRequest::Restore(preview.confirm()));
            }
            (Some(UndoView::Failed { target, .. }), UndoAction::Retry) => target.clone(),
            (Some(UndoView::Preview(preview)), UndoAction::Retry) => {
                self.target(preview.scope.clone(), preview.restore.clone())
            }
            _ => return None,
        };
        Some(FileRequest::Preview(target))
    }

    pub(super) fn receive_files(&mut self, serial: u64, result: Result<FileResult, String>) -> bool {
        let Some(UndoView::Waiting {
            serial: pending,
            target,
            applying,
        }) = &self.undo
        else {
            return false;
        };
        if serial != *pending {
            return false;
        }
        let failed = |message| UndoView::Failed {
            target: target.clone(),
            message,
        };
        self.undo = Some(match result {
            Ok(FileResult::Preview(page))
                if page.thread == target.thread
                    && page.turn == target.turn
                    && page.scope == target.scope
                    && page.restore == target.restore
                    && (!*applying || page.stale) =>
            {
                UndoView::Preview(Arc::from(page))
            }
            Ok(FileResult::Restored(done))
                if *applying
                    && done.thread == target.thread
                    && done.turn == target.turn
                    && done.scope == target.scope =>
            {
                UndoView::Done(Arc::from(done))
            }
            Err(message) => failed(message),
            _ => failed("Lever couldn’t confirm this selection. Review the files again.".into()),
        });
        true
    }
}

impl Unfolded {
    pub(super) fn undo_files(
        &mut self,
        state: &AgentState,
        action: UndoAction,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some(view) = self.changes.as_mut() else {
            return false;
        };
        if !state.connected() || state.thread() != Some(&view.thread) || state.list_view() || view.applying() {
            return false;
        }
        match action {
            UndoAction::Cancel => view.undo = None,
            UndoAction::Choose => view.undo = Some(UndoView::Choosing),
            _ => {
                let Some(request) = view.request(state, action) else {
                    return false;
                };
                let (target, applying) = match &request {
                    FileRequest::Preview(target) => (target.clone(), false),
                    FileRequest::Restore(request) => {
                        (view.target(request.scope.clone(), request.restore.clone()), true)
                    }
                };
                self.undo_serial = self.undo_serial.wrapping_add(1);
                let serial = self.undo_serial;
                view.undo = Some(UndoView::Waiting {
                    serial,
                    target,
                    applying,
                });
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReviewFiles {
                    serial,
                    request: Box::new(request),
                }));
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
        true
    }
}
