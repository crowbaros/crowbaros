// SPDX-License-Identifier: MIT

use crate::agent::transport::SavedAction;
use crowbar_protocol::lever::ProjectScriptStatus;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Scripts {
    pub(crate) saved: Vec<Arc<SavedAction>>,
    pub(crate) last: Option<(Arc<SavedAction>, String)>,
    pub(crate) running: bool,
    loading: bool,
    changed: bool,
}

impl Scripts {
    pub(crate) fn refresh(&mut self, invalidate: bool) -> bool {
        if invalidate {
            self.saved.clear();
        }
        if self.loading {
            self.changed |= invalidate;
            return false;
        }
        self.loading = true;
        true
    }

    pub(crate) fn receive(&mut self, actions: Option<Vec<Arc<SavedAction>>>) -> bool {
        self.loading = false;
        if std::mem::take(&mut self.changed) {
            return false;
        }
        self.saved = actions.unwrap_or_default();
        true
    }

    pub(crate) fn finish(&mut self, result: Result<ProjectScriptStatus, String>) {
        self.running = false;
        if let Some((_, status)) = &mut self.last {
            *status = match result {
                Ok(ProjectScriptStatus::Succeeded) => "Succeeded".to_owned(),
                Ok(ProjectScriptStatus::Failed) => "Failed".to_owned(),
                Ok(ProjectScriptStatus::TimedOut) => "Timed out".to_owned(),
                Ok(ProjectScriptStatus::Stopped) => "Stopped".to_owned(),
                Ok(_) => "Check the project for the result".to_owned(),
                Err(error) => error,
            };
        }
    }

    pub(crate) fn status(&self, action: &SavedAction) -> Option<&str> {
        self.last
            .as_ref()
            .filter(|(last, _)| **last == *action)
            .map(|(_, label)| label.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_during_a_refresh_discards_the_old_reply_and_needs_only_one_new_read() {
        let mut catalog = Scripts::default();
        assert!(catalog.refresh(false));
        assert!(!catalog.refresh(false));
        assert!(catalog.receive(Some(vec![])));
        assert!(catalog.refresh(true));
        for _ in 0..10 {
            assert!(!catalog.refresh(true));
        }
        assert!(!catalog.receive(Some(vec![])));
        assert!(catalog.refresh(false));
        assert!(catalog.receive(None));
        assert!(catalog.saved.is_empty());
    }
}
