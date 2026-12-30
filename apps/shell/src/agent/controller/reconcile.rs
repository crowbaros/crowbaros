// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::slash::MenuKind;
use std::ops::Range;

impl AgentController {
    pub(crate) fn check_public_text(&self, text: &str) -> Result<(), &'static str> {
        if self.composer.secrets.contains_value(&self.current_draft_key(), text) {
            return Err("Keep the secret value out of the message.");
        }
        Ok(())
    }

    pub(crate) fn undo_private_edit(&self, previous: &str, edit: &str) -> Option<String> {
        self.composer
            .secrets
            .undo_private_edit(&self.current_draft_key(), previous, edit)
    }

    pub(super) fn filter_draft_text(&mut self, text: &mut String, effects: &mut Vec<AgentEffect>) -> bool {
        let Some(public) = self.undo_private_edit(self.current_draft(), text) else {
            return true;
        };
        *text = public;
        self.composer.notices.text = Some("Keep the secret value out of the message.".into());
        effects.push(AgentEffect::SetComposerText(text.clone()));
        effects.push(AgentEffect::NotifyDrawer);
        false
    }

    pub(super) fn set_composer_text(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let mut text = text.into();
        if let Err(message) = self.check_public_text(&text) {
            self.composer.notices.text = Some(message.into());
            text = self
                .composer
                .drafts
                .get(&self.current_draft_key())
                .cloned()
                .unwrap_or_default();
        }
        self.write_composer_text(text, effects);
    }

    pub(super) fn complete_text(&mut self, text: String, effects: &mut Vec<AgentEffect>) -> bool {
        if let Err(message) = self.check_public_text(&text) {
            self.composer.notices.text = Some(message.into());
            effects.push(AgentEffect::NotifyDrawer);
            return false;
        }
        self.write_composer_text(text, effects);
        true
    }

    fn write_composer_text(&mut self, text: String, effects: &mut Vec<AgentEffect>) {
        self.composer.replace_draft(&text);
        self.slash_menu.forget_dismissal_unless_for(&text);
        self.composer.sync_current_text(&self.state, &text);
        if let Some(prev) = effects
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEffect::SetComposerText(_)))
        {
            *prev = AgentEffect::SetComposerText(text);
        } else {
            effects.push(AgentEffect::SetComposerText(text));
        }
    }

    pub(super) fn replace_command(
        &mut self,
        range: Range<usize>,
        insert: &str,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let mut draft = self.composer.current_draft.clone();
        let caret = range.start + insert.len();
        draft.replace_range(range, insert);
        if !self.complete_text(draft, effects) {
            return false;
        }
        self.slash_menu.input_changed();
        self.composer.caret = Some(caret);
        true
    }

    pub(super) fn reconcile_ui(&mut self, effects: &mut Vec<AgentEffect>) {
        let needs_choice = self.state.needs_first_run_card();
        if self.was_choosing && !needs_choice {
            self.was_choosing = false;
            if !self.state.list_view() && !self.project_form_open() {
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            effects.push(AgentEffect::AgentKeyboard(true));
        } else if !self.was_choosing && needs_choice {
            self.was_choosing = true;
            if !self.project_form_open() {
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
        }

        if let Some(model) = self.slash_menu.effort_after.clone() {
            if self.state.error().is_some() {
                self.slash_menu.effort_after = None;
            } else if self.state.shown_model().as_deref() == Some(model.as_str())
                && let Some(levels) = self.state.efforts_for(&model)
            {
                let has_levels = !levels.is_empty();
                self.slash_menu.effort_after = None;
                if has_levels && self.composer.current_draft.is_empty() && !self.state.settings_locked() {
                    self.set_composer_text("/effort ", effects);
                }
            }
        }

        self.fetches.catalog_changed(&self.state);
        self.fetches
            .ask_for_thread_instances(&self.state, self.composer.in_conversation_draft(), effects);

        let menu = self.menu();
        let menu_kind = menu.as_ref().map(|m| m.kind);
        if self.slash_menu.last_menu_kind != menu_kind {
            if self.slash_menu.last_menu_kind == Some(MenuKind::Models) {
                self.slash_menu.provider = None;
            }
            if self.slash_menu.last_menu_kind == Some(MenuKind::Targets) {
                self.state.invalidate_delegate_targets();
            }
            self.fetches.menu_closed(
                self.slash_menu.last_menu_kind,
                &self.state,
                &self.composer.current_draft,
            );
            self.slash_menu.last_menu_kind = menu_kind;
        }

        if !self.fetches.reading_history {
            if !self.in_project_conversation() {
                self.fetches.prefetch_offer(&mut self.state, effects);
            }
            self.fetches.ask_for_open_picker(&mut self.state, effects);
            self.fetches.ask_for_menu(&mut self.state, menu.as_ref(), effects);
        }

        let list_open = menu.is_some();
        let list_arrows = menu.as_ref().is_some_and(Menu::takes_arrows);
        let rail_open = menu.as_ref().is_some_and(|m| !m.rail.is_empty());
        self.slash_menu
            .reconcile(menu, &self.composer.current_draft, &self.state);
        effects.push(AgentEffect::SyncComposerMenu {
            list_open,
            list_arrows,
            rail_open,
        });

        self.sync_placeholder(effects);
    }
}
