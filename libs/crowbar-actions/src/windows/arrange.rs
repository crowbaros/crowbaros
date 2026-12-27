// SPDX-License-Identifier: MIT
use super::{WindowOp, validate_workspace};
use crate::error::ActionError;
use crowbar_protocol::lever::{WorkspaceAction, WorkspaceExpectation};
use serde::{Deserialize, Deserializer};

fn expectation<'de, D: Deserializer<'de>>(input: D) -> Result<Option<WorkspaceExpectation>, D::Error> {
    WorkspaceExpectation::deserialize(input).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspacesShowRequest {
    pub(super) workspace: u32,
    #[serde(default, deserialize_with = "expectation")]
    pub(super) expected: Option<WorkspaceExpectation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowsMoveRequest {
    pub(super) window: String,
    pub(super) workspace: u32,
    #[serde(default, deserialize_with = "expectation")]
    pub(super) expected: Option<WorkspaceExpectation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowsFocusRequest {
    pub(super) window: String,
    #[serde(default, deserialize_with = "expectation")]
    pub(super) expected: Option<WorkspaceExpectation>,
}

pub(super) fn checked(op: WindowOp, expected: Option<WorkspaceExpectation>) -> Result<WindowOp, ActionError> {
    let Some(expected) = expected else {
        return Ok(op);
    };
    validate_workspace(expected.workspace)?;
    let valid = |id: &str| !id.is_empty() && id.len() <= 128 && !id.contains(char::is_control);
    if !valid(&expected.thread) || expected.visiting.as_deref().is_some_and(|id| !valid(id)) {
        return Err(ActionError::invalid_input(
            "Give the current thread IDs from desktop_context.",
        ));
    }
    let here = expected.visiting.as_ref() == Some(&expected.thread);
    let (action, window) = match op {
        WindowOp::ShowWorkspace { workspace } if here && workspace == expected.workspace => {
            (WorkspaceAction::Return, None)
        }
        WindowOp::MoveWindow { window, workspace } if workspace == expected.workspace => {
            (WorkspaceAction::BringHere, Some(window))
        }
        WindowOp::FocusWindow { window } if !here => (WorkspaceAction::Visit, Some(window)),
        _ => {
            return Err(ActionError::invalid_input(
                "The action does not match the expected workspace and visit.",
            ));
        }
    };
    Ok(WindowOp::ArrangeAgentWorkspace {
        action,
        window,
        expected,
    })
}
