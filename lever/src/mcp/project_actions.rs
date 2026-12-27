use super::{TOOL_LIST_PROJECTS, TOOL_RUN_PROJECT_SCRIPT, TOOL_UPDATE_PROJECT, unsafe_launch_character};
use crowbar_protocol::lever::{RunProjectScript, UpdateProject};
use serde_json::{Value, json};

pub(crate) const RUN_PROJECT_SCRIPT_TITLE: &str = "Run this project action?";

pub(crate) const UPDATE_PROJECT_TITLE: &str = "Update this project?";

pub(crate) fn valid_project_arguments(input: &Value) -> bool {
    fn present(value: &Value) -> bool {
        match value {
            Value::Null => false,
            Value::Array(items) => items.iter().all(present),
            Value::Object(map) => map.values().all(present),
            _ => true,
        }
    }
    input.is_object() && present(input)
}

pub(super) fn list_projects_tool() -> Value {
    json!({
        "name": TOOL_LIST_PROJECTS,
        "description": "Find this thread’s verified project, saved starting choices, named actions and available copies. No project returns an empty list. Opening a project runs nothing.",
        "inputSchema": {
            "type": "object", "additionalProperties": false,
            "properties": {
                "search":{"type":"string","maxLength":256,"description":"Part of a project name, ID or registered folder path."},
                "pinned_only":{"type":"boolean","default":false},
                "limit":{"type":"integer","minimum":1,"maximum":16},
                "cursor":{"type":"integer","minimum":0,"maximum":u32::MAX}
            }
        },
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

pub(crate) fn update_project_tool() -> Value {
    let label = json!({"type":"string","minLength":1,"maxLength":128});
    json!({
        "name": TOOL_UPDATE_PROJECT,
        "description":"Rename or pin this project, or prepare named actions without running them. Only the person can set starting choices or trust automatic setup.",
        "inputSchema":{
            "type":"object","additionalProperties":false,"required":["project"],
            "properties":{
                "project":{"type":"string","minLength":1,"description":"Project ID or exact unique name."},
                "expected_revision":{"type":"string","description":"Revision from list_projects. Required to replace saved actions."},
                "name":label,
                "pinned":{"type":"boolean"},
                "scripts":{
                    "type":"array","maxItems":16,
                    "description":"The complete action list. Include actions to keep. An empty list removes them all.",
                    "items":{"type":"object","additionalProperties":false,"required":["id","name","command"],
                        "properties":{
                            "id":label,
                            "name":label,
                            "command":{"type":"string","minLength":1,"maxLength":4096,"description":"Exact shell command. Keep credentials out of saved commands."},
                            "icon":label,
                            "folder":{"type":"string","description":"Registered project folder. Omit for the primary folder."},
                            "run_on_copy_create":{"type":"boolean","default":false,"description":"Propose this action for copy setup. This grants no trust."}
                        }
                    }
                }
            }
        },
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false,"openWorldHint":false}
    })
}

pub(crate) fn run_project_script_tool() -> Value {
    json!({
        "name": TOOL_RUN_PROJECT_SCRIPT,
        "description":"Run one saved action in this project and return its command, working directory, bounded output and exit status. Use list_projects to check the definition and any managed copy first. Running a command can change files.",
        "inputSchema":{
            "type":"object","additionalProperties":false,"required":["project","script_id"],
            "properties":{
                "project":{"type":"string","minLength":1,"description":"Project ID or exact unique name."},
                "script_id":{"type":"string","minLength":1,"description":"Saved action ID from list_projects."},
                "expected_revision":{"type":"string","description":"Refuse if the reviewed project definition changed."},
                "integration":{"type":"string","description":"Recovery point from this thread’s integrate_task. With expected_revision, check and record the combined result in the original project folder."},
                "thread_id":{"type":"string","description":"Only this calling thread. Omit for the same result."},
                "copy_path":{"type":"string","description":"Exact managed copy path for this action’s folder. Omit to use this thread’s copy, or the saved folder when this thread has no copy."}
            }
        },
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false,"openWorldHint":true}
    })
}

pub(crate) fn project_request_detail(tool: &str, input: &Value) -> String {
    let invalid = "Check the project and action choices.";
    let mut lines = Vec::new();
    let mut run_fields = input.clone();
    let point = run_fields.as_object_mut().and_then(|args| args.remove("integration"));
    if tool == TOOL_RUN_PROJECT_SCRIPT
        && let Ok(run) = serde_json::from_value::<RunProjectScript>(run_fields)
    {
        lines.push(format!("Project    {}", run.project));
        lines.push(format!("Action    {}", run.script_id));
        if let Some(Value::String(point)) = point {
            lines.push(format!("Recovery point    {point}"));
        }
        if let Some(path) = run.copy_path {
            lines.push(format!("Managed copy    {path}"));
        }
        lines.push("Review the saved command and working folder in Lever’s request.".into());
    }
    if tool == TOOL_UPDATE_PROJECT
        && let Ok(change) = serde_json::from_value::<UpdateProject>(input.clone())
    {
        lines.push(format!("Project    {}", change.project));
        if let Some(name) = change.name {
            lines.push(format!("New name    {name}"));
        }
        if let Some(pinned) = change.pinned {
            lines.push(if pinned { "Pin the project" } else { "Unpin the project" }.into());
        }
        if let Some(scripts) = change.scripts {
            lines.push(format!(
                "Replace the saved actions with {}. Nothing runs.",
                scripts.len()
            ));
            for script in scripts {
                lines.push(format!("{} ({})", script.name, script.id));
                lines.push(format!(
                    "Folder    {}",
                    script.folder.as_deref().unwrap_or("Primary project folder")
                ));
                lines.push(format!("Command    {}", script.command));
            }
        }
    }
    if lines.is_empty() || lines.iter().any(|line| line.contains(unsafe_launch_character)) {
        return invalid.into();
    }
    lines.push("Lever checks the saved project and destination before asking for a decision.".into());
    let detail = lines.join("\n");
    if detail.len() > 16 * 1024 || crate::fulcrum::strip_share_fences(&detail) != detail {
        return invalid.into();
    }
    detail
}
