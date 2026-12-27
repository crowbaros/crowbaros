use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

pub(super) enum Action {
    AppsList,
    AppsStart,
    AppsOpenFolder,
    WindowsList,
    WorkspacesShow,
    WindowsMove,
    WindowsFocus,
    WindowsClose,
    WindowsMinimize,
    WindowsUnminimize,
    WindowsPlacementGet,
    WindowsPlacementSet,
    WindowsPlacementCapture,
    WindowsPlacementReset,
}

/// What every action on windows says about where it is refused.
const WINDOWS_DOOR_NOTE: &str = "Needs no share. Refused while the desktop is locked.";

/// What every action that may move the keyboard says about typing.
const WINDOWS_KEYBOARD_NOTE: &str =
    "A thread's call that would move the person's keyboard while they type is refused; try again once they stop.";

fn workspace_schema(description: &str) -> Value {
    json!({
        "type": "integer",
        "minimum": crate::windows::MIN_WORKSPACE,
        "maximum": crate::windows::MAX_WORKSPACE,
        "description": description
    })
}

fn workspace_expectation(description: &str) -> Value {
    json!({
        "type":"object",
        "description":description,
        "properties":{
            "thread":{"type":"string","minLength":1,"maxLength":128,"description":"Owning thread from desktop_context."},
            "workspace":workspace_schema("The person's current numbered workspace."),
            "visiting":{"type":"string","minLength":1,"maxLength":128,"description":"Thread being visited, even when empty. Omit for no visit."}
        },
        "required":["thread","workspace"],
        "additionalProperties":false
    })
}

fn window_id_schema(description: &str) -> Value {
    json!({
        "type": "string",
        "pattern": crate::windows::WINDOW_ID_PATTERN,
        "description": format!("{description} Fulcrum's window ID: 0x and 1 to 16 lowercase hex digits.")
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    match action {
        Action::AppsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List desktop applications that can be started.".to_string(),
            description: "List startable desktop applications from system launcher entries and the person's own entries in ~/.local/share/applications, with each app's desktop entry ID, localized name, description, and the MIME types and URI schemes it opens.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "apps": {
                        "type": "array",
                        "description": "Startable desktop applications, sorted by name.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": {
                                    "type": "string",
                                    "description": "Desktop entry ID (for example 'foot.desktop' or 'com.crowbaros.Editor.desktop')."
                                },
                                "name": {
                                    "type": "string",
                                    "description": "Localized application display name."
                                },
                                "description": {
                                    "type": "string",
                                    "description": "Localized application description or comment (empty if none)."
                                },
                                "mime_types": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "description": "MIME types and URI schemes (such as 'text/plain' or 'x-scheme-handler/https') the application declares it can open."
                                }
                            },
                            "required": ["id", "name", "description", "mime_types"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["apps"],
                "additionalProperties": false
            }),
        },
        Action::AppsOpenFolder => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Open an existing folder in Files or the default terminal.".into(),
            description: "The terminal starts in this folder. A thread opens its own window by default. Choose 'person' to open it on the person's desktop without sharing it.".into(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "app": {"type":"string","enum":["files","terminal"]},
                    "path": {"type":"string","minLength":1,"description":"Absolute folder path."},
                    "for": {"type":"string","enum":["agent","person"],"description":"Only a thread may choose agent."}
                },
                "required":["app","path"],
                "additionalProperties":false
            }),
            output_schema: json!({
                "type":"object",
                "properties":{
                    "app":{"type":"string","enum":["files","terminal"]},
                    "path":{"type":"string","description":"Resolved folder path."},
                    "for":{"type":"string","enum":["agent","person"]}
                },
                "required":["app","path","for"],
                "additionalProperties":false
            }),
        },
        Action::AppsStart => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Start an installed desktop application by its ID.".to_string(),
            description: "Start a desktop application by its launcher entry ID (from 'apps list'). Optionally pass local file paths or a link (URI) to open. Called by a thread, it starts the thread's own app: its windows open in the thread's Agent's workspace, where the thread uses them with no share, and never take the person's keyboard. Pass 'for': 'person' to start it as the person's app on their workspace, for the person to use, through Base's launcher service and outside the thread's control group; its window still never takes the person's keyboard while they type. Called by the person, it always starts the person's app.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Desktop entry ID from 'apps list' (for example 'foot.desktop' or 'com.crowbaros.Editor.desktop')."
                    },
                    "files": {
                        "type": "array",
                        "items": { "type": "string", "minLength": 1 },
                        "maxItems": crate::apps::MAX_START_ARGS,
                        "description": "Optional list of file paths to open in the app (cannot be combined with 'link')."
                    },
                    "link": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Optional URI link to open in the app, such as 'https://example.org' (cannot be combined with 'files')."
                    },
                    "for": {
                        "type": "string",
                        "enum": ["agent", "person"],
                        "description": "Whose app to start. 'agent' (a thread's default) starts it in the calling thread's Agent's workspace, to work in. 'person' starts it on the person's workspace, for the person to use. Only a thread may pass 'agent'."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Desktop entry ID of the started application."
                    },
                    "name": {
                        "type": "string",
                        "description": "Display name of the started application."
                    },
                    "started": {
                        "type": "boolean",
                        "description": "Always true when the application was started."
                    },
                    "for": {
                        "type": "string",
                        "enum": ["agent", "person"],
                        "description": "Whose app was started: 'agent', in the calling thread's Agent's workspace, or 'person', on the person's workspace."
                    }
                },
                "required": ["id", "name", "started", "for"],
                "additionalProperties": false
            }),
        },
        Action::WindowsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List the person's windows and the workspace that shows.".to_string(),
            description: format!("List every window on the desktop with its ID, app, title, workspace, and display, whether it has the person's keyboard, and whether it is minimized, as the desktop context gives them, and the workspace that shows. It never gives what a window holds. {WINDOWS_DOOR_NOTE}"),
            mutates: false,
            needs_root: false,
            input_schema: empty_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "workspace": workspace_schema("The workspace that shows, from 1 to 9."),
                    "windows": {
                        "type": "array",
                        "description": "Every window the actions may reach. The shell's bar, the Agent's surface, asks, and the lock screen are never listed.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": window_id_schema("The window's ID."),
                                "app_id": {
                                    "type": "string",
                                    "description": "The app's ID (for example 'foot' or 'com.crowbaros.Editor'), empty when the app gave none."
                                },
                                "title": {
                                    "type": "string",
                                    "description": "The window's title."
                                },
                                "workspace": workspace_schema("The workspace the window is on."),
                                "display": {
                                    "type": ["string", "null"],
                                    "description": "The display the window is on (for example 'HDMI-A-1'), or null when it is on none."
                                },
                                "focused": {
                                    "type": "boolean",
                                    "description": "Whether the window has the person's keyboard."
                                },
                                "minimized": {
                                    "type": "boolean",
                                    "description": "Whether the window is minimized."
                                },
                                "geometry": {
                                    "type": "object", "additionalProperties": false,
                                    "description": "Outer frame relative to the display's usable area, when available.",
                                    "required": ["state", "x", "y", "width", "height", "usable_width", "usable_height", "x_bp", "y_bp", "width_bp", "height_bp"],
                                    "properties": {
                                        "state": {"enum": ["floating","snapped","maximized","fullscreen","minimized"]},
                                        "x": {"type":"integer"}, "y": {"type":"integer"},
                                        "width": {"type":"integer"}, "height": {"type":"integer"},
                                        "usable_width": {"type":"integer"}, "usable_height": {"type":"integer"},
                                        "x_bp": {"type":"integer"}, "y_bp": {"type":"integer"},
                                        "width_bp": {"type":"integer"}, "height_bp": {"type":"integer"}
                                    }
                                }
                            },
                            "required": ["id", "app_id", "title", "workspace", "display", "focused", "minimized"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["workspace", "windows"],
                "additionalProperties": false
            }),
        },
        Action::WorkspacesShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show one of the person's workspaces.".to_string(),
            description: format!("Show a workspace, from 1 to 9. Showing another workspace takes the keyboard from the window that had it. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "expected": workspace_expectation("Return only from this thread's current visit, even after the last window closes."),
                    "workspace": workspace_schema("The workspace to show, from 1 to 9.")
                },
                "required": ["workspace"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "workspace": workspace_schema("The workspace that now shows."),
                    "shown": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum showed the workspace."
                    }
                },
                "required": ["workspace", "shown"],
                "additionalProperties": false
            }),
        },
        Action::WindowsMove => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Move one of the person's windows to a workspace.".to_string(),
            description: format!("Move a window (by its ID from 'windows list') to a workspace, from 1 to 9. Without expected, the workspace that shows stays the same. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'."),
                    "expected": workspace_expectation("Bring a window from its owner's Agent workspace, restore it and end any visit in one step."),
                    "workspace": workspace_schema("The workspace to move it to, from 1 to 9.")
                },
                "required": ["window", "workspace"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window that moved."),
                    "workspace": workspace_schema("The workspace it is now on."),
                    "moved": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum moved the window."
                    }
                },
                "required": ["window", "workspace", "moved"],
                "additionalProperties": false
            }),
        },
        Action::WindowsFocus => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Give one of the person's windows the keyboard.".to_string(),
            description: format!("Show a window's workspace, unminimize it if minimized, raise the window, and give it the person's keyboard. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "expected": workspace_expectation("Visit only if the window is still in its owner's Agent workspace and the current visit matches."),
                    "window": window_id_schema("The window's ID from 'windows list'.")
                },
                "required": ["window"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window that has the keyboard."),
                    "focused": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum gave the window the keyboard."
                    }
                },
                "required": ["window", "focused"],
                "additionalProperties": false
            }),
        },
        Action::WindowsClose => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Ask one of the person's windows to close.".to_string(),
            description: format!("Ask a window to close, as its own close (Super+W) would, and say whether it closed. The app may ask the person first, for example to save, or refuse. Fulcrum watches the window for up to one and a half seconds: the answer says it closed, or that it is still open, with the ID of a dialog its app opened if it opened one. A window still open with no dialog may be asking something inside itself, such as whether to save: look at it before acting again. Since that answer may be a window that takes the keyboard, a thread's close always waits while the person types. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'.")
                },
                "required": ["window"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window asked to close."),
                    "closed": {
                        "type": "boolean",
                        "description": "True when the window went away. False when it is still open: its app may be asking something, such as whether to save."
                    },
                    "dialog": window_id_schema("Given only when the window is still open and its app opened a dialog for it: the dialog's ID.")
                },
                "required": ["window", "closed"],
                "additionalProperties": false
            }),
        },
        Action::WindowsMinimize => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Minimize one of the person's windows.".to_string(),
            description: format!("Hide a window in place on its workspace, preserving its workspace and layout mode. Refused for typing for a thread when the window holds the person's keyboard or is the focus-return target behind the Agent's surface, launcher, or an ask. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'.")
                },
                "required": ["window"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window that was minimized."),
                    "minimized": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum minimized the window."
                    }
                },
                "required": ["window", "minimized"],
                "additionalProperties": false
            }),
        },
        Action::WindowsUnminimize => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Unminimize one of the person's windows without moving the keyboard.".to_string(),
            description: format!("Restore a minimized window in place on its workspace without switching workspaces or moving the person's keyboard. Never refused while the person types. {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'.")
                },
                "required": ["window"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window that was unminimized."),
                    "unminimized": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum unminimized the window."
                    }
                },
                "required": ["window", "unminimized"],
                "additionalProperties": false
            }),
        },
        Action::WindowsPlacementGet => placement_descriptor(id, "Read", "Read the global default and every per-app override. A missing global rectangle means CrowbarOS defaults.", false, empty_input_schema()),
        Action::WindowsPlacementSet => placement_descriptor(id, "Set", "Supply all four outer-frame coordinates in basis points of the usable display (10000 is 100%). Left plus width and top plus height cannot exceed 10000. Set apply_size alone to change an existing rule. For one app, mode app_default opts out of the global rule and takes no rectangle or size switch.", true, placement_set_schema()),
        Action::WindowsPlacementCapture => placement_descriptor(id, "Capture", "Save a floating or snapped window's visible outer frame as the global opening default. Include its exact app_id to save an override for that app. Float or snap a minimized, maximized or fullscreen window first.", true, json!({
            "type":"object","required":["window"],"additionalProperties":false,
            "properties":{"window":window_id_schema("The eligible window's ID."),"app_id":captured_app_schema()}
        })),
        Action::WindowsPlacementReset => placement_descriptor(id, "Reset", "Remove the global opening default. Supply only app_id to restore inheritance for one app, or only all=true to remove every rule.", true, json!({
            "type":"object","additionalProperties":false,
            "properties":{"app_id":placement_app_schema(),"all":{"type":"boolean"}}
        })),
    }
}

fn captured_app_schema() -> Value {
    json!({"type":"string","minLength":1,"maxLength":255,"description":"The selected window's app_id from windows list. Use printable ASCII without spaces, quotes or backslashes."})
}

fn placement_app_schema() -> Value {
    let mut schema = captured_app_schema();
    schema["description"] = json!(
        "Wayland app_id from windows list, or com.crowbaros.Agent for Lever, the Agent's surface popped out into a window, which the list omits. Use printable ASCII without spaces, quotes or backslashes."
    );
    schema
}

fn placement_properties() -> Value {
    json!({
        "x_bp":{"type":"integer","minimum":0,"maximum":9999},
        "y_bp":{"type":"integer","minimum":0,"maximum":9999},
        "width_bp":{"type":"integer","minimum":1,"maximum":10000},
        "height_bp":{"type":"integer","minimum":1,"maximum":10000},
        "apply_size":{"type":"boolean","description":"Apply the size as well as the position. Defaults to true for a new rectangle."}
    })
}

fn placement_set_schema() -> Value {
    let mut properties = placement_properties();
    properties["app_id"] = placement_app_schema();
    properties["mode"] = json!({"type":"string","enum":["custom","app_default"]});
    json!({"type":"object","minProperties":1,"additionalProperties":false,"properties":properties})
}

fn placement_report_schema() -> Value {
    let rectangle = json!({
        "type":"object","additionalProperties":false,
        "required":["x_bp","y_bp","width_bp","height_bp","apply_size"],
        "properties":placement_properties()
    });
    json!({
        "type":"object","additionalProperties":false,"required":["settings","live"],
        "properties":{
            "live":{"type":"boolean","description":"Whether Fulcrum supplied or applied these settings live."},
            "settings":{
                "type":"object","additionalProperties":false,"required":["schema_version","global","apps"],
                "properties":{
                    "schema_version":{"type":"integer","const":crate::windows::placement::WINDOWS_SCHEMA_VERSION},
                    "global":{"oneOf":[{"type":"null"},rectangle]},
                    "apps":{"type":"object","maxProperties":crate::windows::placement::MAX_APP_OVERRIDES,
                        "additionalProperties":{"oneOf":[
                            {"type":"object","additionalProperties":false,"required":["mode"],
                             "properties":{"mode":{"const":"app_default"}}},
                            {"type":"object","additionalProperties":false,"required":["mode","placement"],
                             "properties":{"mode":{"const":"custom"},"placement":rectangle}}
                        ]}
                    }
                }
            }
        }
    })
}

fn placement_descriptor(
    id: ActionId,
    verb: &str,
    description: &str,
    mutates: bool,
    input_schema: Value,
) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: format!("{verb} window opening placement rules."),
        description: description.into(),
        mutates,
        needs_root: false,
        input_schema,
        output_schema: placement_report_schema(),
    }
}
