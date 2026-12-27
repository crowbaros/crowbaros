use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::software::updates::MAX_PROGRESS_WAIT;
use serde_json::{Value, json};

fn version_schema() -> Value {
    json!({ "type": ["string", "null"] })
}

fn label_schema() -> Value {
    json!({
        "type": "string",
        "description": "The app's name as people know it, followed by its recipe's file name unless CrowbarOS ships that recipe."
    })
}

fn when_schema(description: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "description": description })
}

pub(super) fn processes_schema(description: &str) -> Value {
    json!({
        "type": "array",
        "description": description,
        "items": {
            "type": "object",
            "properties": {
                "pid": { "type": "integer", "minimum": 1 },
                "command": { "type": "string" }
            },
            "required": ["pid", "command"],
            "additionalProperties": false
        }
    })
}

pub(super) fn vendor_check_item_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "label": label_schema(),
            "status": {
                "type": "string",
                "enum": ["available", "up_to_date", "updates_itself", "nothing_to_update", "with_system", "unreachable", "failed", "held"]
            },
            "release": { "type": "string" },
            "version": { "type": "string" },
            "message": { "type": "string" },
            "running": processes_schema("For an app with a release available, its own processes running now."),
            "download": {
                "type": "integer",
                "minimum": 0,
                "description": "For an app with a release available, the bytes to download, where the release says them."
            }
        },
        "required": ["name", "label", "status"],
        "additionalProperties": false
    })
}

fn step_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "step": {
                "type": "string",
                "enum": ["look", "ask", "snapshot", "download", "install", "set_up", "remove", "system", "apps", "clean_up"]
            },
            "state": { "type": "string", "enum": ["waiting", "running", "done", "failed", "skipped"] },
            "at": when_schema("When it began, in Unix seconds."),
            "done": { "type": "integer", "minimum": 0 },
            "total": { "type": "integer", "minimum": 0 },
            "now": { "type": "string", "description": "The app or package under way." }
        },
        "required": ["step", "state"]
    })
}

fn restart_schema(description: &str) -> Value {
    json!({
        "type": "array",
        "items": { "type": "string", "enum": ["kernel", "graphics_driver", "core_library"] },
        "description": description
    })
}

fn result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "finished_at": when_schema("In Unix seconds."),
            "outcome": { "type": "string", "enum": ["updated", "nothing_to_do", "refused", "no_snapshot", "failed"] },
            "message": { "type": "string" },
            "no_snapshot": { "type": "object" },
            "updated": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "kind": { "type": "string", "enum": ["app", "package"] },
                        "name": { "type": "string" },
                        "label": label_schema(),
                        "from": version_schema(),
                        "to": { "type": "string" }
                    },
                    "required": ["kind", "name", "to"]
                }
            },
            "failed": {
                "type": "array",
                "description": "Each app, or Void's packages as a whole, that was not updated, and why. An unchecked kind means that its updates could not be looked up.",
                "items": {
                    "type": "object",
                    "properties": {
                        "kind": { "type": "string", "enum": ["app", "held", "system", "unchecked_void", "unchecked_vendors"] },
                        "name": { "type": "string" },
                        "label": label_schema(),
                        "version": { "type": "string", "description": "The version an app was left at, where that is known." },
                        "message": { "type": "string" }
                    },
                    "required": ["kind", "name", "message"]
                }
            },
            "alone": {
                "type": "array",
                "description": "The apps with a newer release that the update left out, each with why as its message. None of them failed, and 'vendor-apps update' updates one. Left out when there is none.",
                "items": vendor_check_item_schema()
            },
            "reopen": {
                "type": "array",
                "items": { "type": "string" },
                "description": "The apps, by label, that still run their old version until they are opened again."
            },
            "restart": restart_schema("Why the machine should restart. Empty when it need not."),
            "cleaned": {
                "type": "object",
                "description": "What the update left behind and then removed. Left out when it did not come as far as that.",
                "properties": {
                    "kernels": { "type": "array", "items": { "type": "string" }, "description": "The versions of the old kernels." },
                    "packages": { "type": "array", "items": { "type": "string" }, "description": "The packages nothing used." },
                    "downloads": { "type": "integer", "minimum": 0, "description": "How many downloaded package files." },
                    "bytes": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "How much all of it held. What a snapshot still holds is free once that snapshot goes."
                    },
                    "problems": { "type": "array", "items": { "type": "string" }, "description": "What could not be removed, and why." }
                },
                "required": ["kernels", "packages", "downloads", "bytes", "problems"]
            }
        },
        "required": ["finished_at", "outcome", "updated", "failed", "reopen", "restart"]
    })
}

fn report_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "state": {
                "type": "string",
                "enum": ["none", "looking", "asking", "running", "finished", "cancelled", "interrupted"]
            },
            "job": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "started_at": when_schema("In Unix seconds."),
                    "steps": { "type": "array", "items": step_schema() },
                    "update": {
                        "type": "object",
                        "properties": {
                            "snapshot": {
                                "type": "string",
                                "description": "The label of the snapshot it made, which goes back to before it."
                            },
                            "restart": restart_schema("Why the machine should restart, as an update before this one said and nobody answered. For one cut short once Void's packages were updated, also why it needs one itself.")
                        }
                    },
                    "result": result_schema()
                },
                "required": ["id", "started_at", "steps"]
            }
        },
        "required": ["state"],
        "additionalProperties": false
    })
}

pub(super) fn check(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_string(),
        act: id.act().to_string(),
        summary: "Check what an update of everything would change, installing nothing.".to_string(),
        description: "List the Void packages and the installed vendor apps that have an update, reading Void's index in memory and each vendor's latest release. Needs no root and no ask, and installs nothing. 'packages' is null when Void was not reached. To install them use 'software update-everything'. It leaves out an app whose files only root can change, or whose recipe runs a command as root: such an app has why as its message, and 'vendor-apps update' updates it.".to_string(),
        mutates: false,
        needs_root: false,
        input_schema: empty_input_schema(),
        output_schema: json!({
            "type": "object",
            "properties": {
                "checked_at": when_schema("When the look began, in Unix seconds."),
                "packages": {
                    "type": ["array", "null"],
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "action": { "type": "string", "enum": ["update", "install", "remove", "reinstall", "downgrade"] },
                            "from": version_schema(),
                            "to": version_schema(),
                            "download": { "type": "integer", "minimum": 0 },
                            "size": { "type": "integer", "minimum": 0 }
                        },
                        "required": ["name", "action", "download", "size"],
                        "additionalProperties": false
                    }
                },
                "apps": { "type": "array", "items": vendor_check_item_schema() },
                "problems": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "source": { "type": "string", "enum": ["void", "vendors"] },
                            "message": { "type": "string" }
                        },
                        "required": ["source", "message"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["checked_at", "packages", "apps", "problems"],
            "additionalProperties": false
        }),
    }
}

pub(super) fn update_everything(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_string(),
        act: id.act().to_string(),
        summary: "Bring the machine up to date: Void packages and vendor apps, after a snapshot, behind one ask.".to_string(),
        description: "Bring the whole machine up to date: Void packages and vendor apps, after a snapshot, behind one ask. It leaves out an app whose files only root can change, or whose recipe runs a command as root. One that has a newer release is in 'alone' of the result, also when the outcome is nothing_to_do: say so, and update it with 'vendor-apps update', which asks for it, when the person wants that. When no snapshot can be made, nothing is updated. Once the system is up to date, it removes old kernels, packages nothing uses and downloaded package files. When only vendor apps have updates and none needs a Void package, there is no ask and no snapshot, since no snapshot holds the home, and the apps are updated at once. From a thread it answers once the person said yes, or at once when there is no ask, and then goes on by itself, also after a Stop. Follow it with 'software progress' and wait while its state is looking, asking or running. Pass without_snapshot only when the person chose to go on without one.".to_string(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type": "object",
            "properties": {
                "without_snapshot": {
                    "type": "boolean",
                    "description": "Update with no snapshot to go back to. Only when the person chose that."
                },
                "background": {
                    "type": "boolean",
                    "description": "Answer as soon as the update has begun, and let it and its ask go on alone. A thread's update does so at the yes without this."
                }
            },
            "additionalProperties": false
        }),
        output_schema: report_schema(),
    }
}

pub(super) fn progress(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_string(),
        act: id.act().to_string(),
        summary: "Say where the current or last update of everything is.".to_string(),
        description: "Read where the current or last 'software update-everything' is, and how it went once it is finished: what was updated, what failed and why, which apps it left out ('alone', whose files only root can change or whose recipe runs a command as root, each for 'vendor-apps update'), which apps to open again, whether the machine should restart, and what was cleaned up. With 'wait', answer when its state changes or after that many seconds.".to_string(),
        mutates: false,
        needs_root: false,
        input_schema: json!({
            "type": "object",
            "properties": {
                "wait": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_PROGRESS_WAIT,
                    "description": "Seconds to wait for a change. 0, the default, answers at once."
                }
            },
            "additionalProperties": false
        }),
        output_schema: report_schema(),
    }
}
