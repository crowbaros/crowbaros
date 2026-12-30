// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::types::SubagentTarget;

pub(super) struct SubagentInput {
    pub(super) target: SubagentTarget,
    pub(super) field: Entity<crowbar_ui::TextInput>,
    _changed: Subscription,
}

impl SubagentInput {
    pub(super) fn new(
        target: SubagentTarget,
        draft: String,
        palette: crowbar_ui::UiPalette,
        cx: &mut Context<AgentSurface>,
    ) -> Self {
        let field = cx.new(|cx| {
            let field = crowbar_ui::TextInput::new("Message this subagent", 16384, cx)
                .with_aria_label("Message this subagent")
                .with_submit_cancel_keys(false);
            let mut field = PROJECT_NAME_FIELD.fit(field, palette);
            field.set_text(draft, cx);
            field
        });
        let owner = target.clone();
        let changed = cx.subscribe(&field, move |this, field, event, cx| {
            if *event == crowbar_ui::TextInputEvent::Changed
                && this.subagent_input().is_some_and(|editor| editor.target == owner)
            {
                this.edit_subagent(&owner, field.read(cx).text().to_owned(), cx);
                cx.notify();
            }
        });
        Self {
            target,
            field,
            _changed: changed,
        }
    }
}
