use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::software::{MAX_QUERY_CHARS, MAX_SEARCH_LIMIT};
use crowbar_ipc::root_helper::{CORES_DIR, CORES_IN_HOME, PowerAct, SERVICE_SOURCE_DIR, ServiceAct};
use serde_json::{Value, json};

#[derive(PartialEq, Eq)]
pub(super) enum Action {
    PowerRestart,
    PowerOff,
    PowerSleep,
    SnapshotsList,
    SnapshotsCreate,
    SnapshotsRestore,
    SoftwareSearch,
    SoftwareShow,
    SoftwareInstall,
    SoftwareRemove,
    SoftwareUpdate,
    ServicesList,
    ServicesShow,
    ServicesStart,
    ServicesStop,
    ServicesRestart,
    ServicesEnable,
    ServicesDisable,
    DiagnosticsCore,
}

/// What every action on a service says about the services Base keeps up.
fn kept_up_note() -> String {
    let names: Vec<&str> = crowbar_ipc::root_helper::KEPT_UP_SERVICES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    format!(
        "Base keeps these up, and refuses to stop, restart or turn them off, with the reason, before any ask: {}.",
        names.join(", ")
    )
}

const PARTIAL: &str = "When incomplete is true, a repository did not answer. A package or version missing from the result may still be available.";

const ABOUT_APPS: &str = "app is the one the package is known by, but the package can be far more than that app, as nvidia is, and other packages can have an app of the same name. So with the person, give the app's name together with the package's, and before an install or removal say what the package is from its description. software install and remove take the package's name.";

fn packaged_app_schema() -> Value {
    json!({
        "type": "object",
        "description": "An app in the package. Its line and categories are about the app, not the package.",
        "properties": {
            "entry": { "type": "string", "description": "The ID of its launcher entry, which apps start takes once it is installed." },
            "name": { "type": "string" },
            "line": { "type": "string", "description": "What it is." },
            "categories": { "type": "array", "items": { "type": "string" } },
            "icon": { "type": ["string", "null"], "description": "The path of its icon, a PNG." }
        },
        "required": ["entry", "name", "line", "categories", "icon"],
        "additionalProperties": false
    })
}

fn service_name_input_schema(description: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "minLength": 1,
                "maxLength": 64,
                "pattern": "^[A-Za-z0-9_@][A-Za-z0-9._@-]*$",
                "description": description
            }
        },
        "required": ["name"],
        "additionalProperties": false
    })
}

fn service_act_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ServiceAct::ALL.map(ServiceAct::name) },
            "service": { "type": "string" },
            "exit_code": { "type": "integer" }
        },
        "required": ["action", "service", "exit_code"],
        "additionalProperties": false
    })
}

fn service_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "The service's name, its directory in /var/service." },
            "state": {
                "type": "string",
                "enum": ["run", "down", "finish", "unknown"],
                "description": "What runit says it is doing: running, not running, running its finish script, or unknown (see detail)."
            },
            "pid": { "type": ["integer", "null"], "minimum": 0, "description": "Its process, while it runs." },
            "seconds": { "type": ["integer", "null"], "minimum": 0, "description": "How long it has been in this state." },
            "normally_up": {
                "type": ["boolean", "null"],
                "description": "Whether runit starts it at boot, or null when the report does not say."
            },
            "paused": { "type": "boolean", "description": "Whether it is paused." },
            "want": {
                "type": ["string", "null"],
                "enum": ["up", "down", null],
                "description": "Where runit has been told to bring it and it has not yet gone."
            },
            "kept_up": {
                "type": ["string", "null"],
                "description": "When Base keeps it up, what it is: services stop, services restart and services disable refuse it, and services start may bring it back."
            },
            "detail": { "type": ["string", "null"], "description": "For an unknown state, what runit said." }
        },
        "required": ["name", "state", "pid", "seconds", "normally_up", "paused", "want", "kept_up", "detail"],
        "additionalProperties": false
    })
}

fn software_result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string" },
            "packages": {
                "type": "array",
                "items": { "type": "string" }
            },
            "exit_code": { "type": "integer" }
        },
        "required": ["action", "exit_code"],
        "additionalProperties": false
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    match action {
        Action::SnapshotsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List read-only system snapshots.".to_string(),
            description: "List read-only Btrfs system snapshots and any rollback staged for the next boot through Base's root helper, with no password and no ask.".to_string(),
            mutates: false,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "snapshots": {
                        "type": "array",
                        "description": "Read-only system snapshots, newest first.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": {
                                    "type": "string",
                                    "description": "Snapshot label."
                                },
                                "created": {
                                    "type": "string",
                                    "description": "Btrfs snapshot creation timestamp."
                                },
                                "exclusive_bytes": {
                                    "type": ["integer", "null"],
                                    "minimum": 0,
                                    "description": "Bytes charged exclusively to this snapshot, or null while Btrfs quota counters are unavailable."
                                }
                            },
                            "required": ["label", "created", "exclusive_bytes"],
                            "additionalProperties": false
                        }
                    },
                    "pending": {
                        "type": ["string", "null"],
                        "description": "Snapshot label staged for restore on the next boot, or null if none is staged."
                    }
                },
                "required": ["snapshots", "pending"],
                "additionalProperties": false
            }),
        },
        Action::PowerRestart | Action::PowerOff | Action::PowerSleep => {
            let (summary, description) = match action {
                Action::PowerRestart => (
                    "Restart the machine. Apps close without saving.",
                    format!(
                        "Restart the machine now ({}) via Base's root helper behind Fulcrum's ask. Apps close without saving.",
                        PowerAct::Restart.program()
                    ),
                ),
                Action::PowerOff => (
                    "Power off the machine. Apps close without saving.",
                    format!(
                        "Power off the machine now ({}) via Base's root helper behind Fulcrum's ask. Apps close without saving.",
                        PowerAct::Off.program()
                    ),
                ),
                _ => (
                    "Lock the desktop and sleep the machine.",
                    format!(
                        "Lock the desktop and suspend the machine ({}) via Base's root helper behind Fulcrum's ask. Returns when the machine wakes.",
                        PowerAct::Sleep.program()
                    ),
                ),
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description,
                mutates: true,
                needs_root: true,
                input_schema: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
                output_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["restart", "off", "sleep"] },
                        "exit_code": { "type": "integer" }
                    },
                    "required": ["action", "exit_code"],
                    "additionalProperties": false
                }),
            }
        }
        Action::SnapshotsCreate | Action::SnapshotsRestore => {
            let (summary, description) = if action == Action::SnapshotsCreate {
                (
                    "Take a read-only snapshot of system files, excluding home.",
                    "Make a read-only Btrfs snapshot of the system files, named by its label, via Base's root helper behind Fulcrum's ask. The person's home is not in it.",
                )
            } else {
                (
                    "Restore system files from a snapshot at the next boot. Home stays intact.",
                    "Stage a read-only system snapshot so the system files return to it at the next boot, via Base's root helper behind Fulcrum's ask. The person's home stays as it is.",
                )
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description: description.to_string(),
                mutates: true,
                needs_root: true,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "label": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 48,
                            "pattern": "^[A-Za-z0-9][A-Za-z0-9_-]*$",
                            "description": "The snapshot's label: letters, digits, hyphens, or underscores, starting with a letter or digit."
                        }
                    },
                    "required": ["label"],
                    "additionalProperties": false
                }),
                output_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["create", "restore"] },
                        "label": { "type": "string" }
                    },
                    "required": ["action", "label"],
                    "additionalProperties": false
                }),
            }
        }
        Action::SoftwareSearch => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Search Void packages by name or description. For an app, look in vendor-apps list first.".to_string(),
            description: format!("Search Void Linux repositories for packages matching a name or description, returning each match's version, summary, and installed version if installed. A package is found by the names of the apps in it too. {ABOUT_APPS} {PARTIAL} A package with only other_apps is a collection. Runs as the person with no root and no ask. When the person names an app, look in vendor-apps list first, also for one Void has. An app that neither has needs a recipe, which vendor-apps save makes."),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "maxLength": MAX_QUERY_CHARS,
                        "description": "Package name or description substring to match against Void packages (empty string lists available packages up to limit)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_SEARCH_LIMIT,
                        "description": "Maximum number of matches to return (up to 500). Without it, up to 200 that fit in 45 KB. The package of that very name comes first, then one with an app of that name, then packages with an app whose name matches."
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "packages": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "version": { "type": "string" },
                                "description": { "type": "string" },
                                "installed": { "type": "boolean" },
                                "installed_version": { "type": ["string", "null"] },
                                "app": packaged_app_schema(),
                                "other_apps": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "description": "The names of the other apps in the package, which are installed and removed with it. software show has more on each."
                                }
                            },
                            "required": ["name", "version", "description", "installed", "installed_version"],
                            "additionalProperties": false
                        }
                    },
                    "total": { "type": "integer", "minimum": 0 },
                    "truncated": { "type": "boolean" },
                    "incomplete": { "type": "boolean", "description": PARTIAL }
                },
                "required": ["query", "packages", "total", "truncated"],
                "additionalProperties": false
            }),
        },
        Action::SoftwareShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show details and installed status for a Void package.".to_string(),
            description: format!("Show a Void Linux package's repository version, description, installed and download sizes, license, the apps in it, and whether and what version is installed. {ABOUT_APPS} {PARTIAL} Runs as the person with no root and no ask."),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "package": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "pattern": "^[A-Za-z0-9][A-Za-z0-9._+~-]*$",
                        "description": "Void XBPS package name (or name-version identifier) to inspect."
                    }
                },
                "required": ["package"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "version": { "type": "string" },
                    "description": { "type": "string" },
                    "installed": { "type": "boolean" },
                    "installed_version": { "type": ["string", "null"] },
                    "installed_size": { "type": ["string", "null"] },
                    "download_size": { "type": ["string", "null"] },
                    "license": { "type": ["string", "null"] },
                    "homepage": { "type": ["string", "null"] },
                    "repository": { "type": ["string", "null"] },
                    "incomplete": { "type": "boolean", "description": PARTIAL },
                    "architecture": { "type": ["string", "null"] },
                    "app": packaged_app_schema(),
                    "other_apps": {
                        "type": "array",
                        "items": packaged_app_schema(),
                        "description": "The other apps in the package, which are installed and removed with it."
                    }
                },
                "required": [
                    "name",
                    "version",
                    "description",
                    "installed",
                    "installed_version",
                    "installed_size",
                    "download_size",
                    "license",
                    "homepage",
                    "repository",
                    "architecture"
                ],
                "additionalProperties": false
            }),
        },
        Action::SoftwareInstall => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Install one or more Void packages.".to_string(),
            description: "Install one or more Void Linux packages via Base's root helper behind Fulcrum's ask, with no password and no terminal. When the person names an app, look in vendor-apps list first. Install one it has with vendor-apps install, which for an app of Void's packages, such as tailscale, also turns on its services and runs its setup.".to_string(),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "packages": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "items": { "type": "string" },
                        "description": "Void XBPS package names (or name-version identifiers) to install. For an app, look in vendor-apps list first."
                    }
                },
                "required": ["packages"],
                "additionalProperties": false
            }),
            output_schema: software_result_schema(),
        },
        Action::SoftwareRemove => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Remove the named Void packages.".to_string(),
            description: "Remove the named Void Linux packages, and no other, via Base's root helper behind Fulcrum's ask, with no password and no terminal. One that another installed package needs is refused. What only they needed stays. Remove an app of kind void in vendor-apps list, such as tailscale, with vendor-apps remove, which also turns off the services it turned on.".to_string(),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "packages": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "items": { "type": "string" },
                        "description": "Void XBPS package names to remove. For an app, look in vendor-apps list first."
                    }
                },
                "required": ["packages"],
                "additionalProperties": false
            }),
            output_schema: software_result_schema(),
        },
        Action::SoftwareUpdate => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Update Void packages only, not vendor apps.".to_string(),
            description: "Synchronize repositories and apply available Void Linux updates, XBPS itself first (xbps-install -Su xbps, then xbps-install -Su), via Base's root helper behind Fulcrum's ask. To bring the whole machine up to date use 'software update-everything'.".to_string(),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: software_result_schema(),
        },
        Action::ServicesList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List Base's services and what each is doing.".to_string(),
            description: format!(
                "List every runit service enabled in /var/service, with its state, process, and how long it has been in that state, as Base last published them (every five seconds). Needs no root and no ask. A report older than 20 seconds is refused as unavailable. {}",
                kept_up_note()
            ),
            mutates: false,
            needs_root: false,
            input_schema: empty_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "services": { "type": "array", "items": service_schema() },
                    "report_age_secs": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "How many seconds ago Base wrote the report."
                    }
                },
                "required": ["services", "report_age_secs"],
                "additionalProperties": false
            }),
        },
        Action::ServicesShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show what one service is doing.".to_string(),
            description: "Show one runit service's state, process, and how long it has been in that state, as Base last published them. Needs no root and no ask. A service that is not enabled is invalid input.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 255,
                        "description": "The service's name, as services list gives it."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: service_schema(),
        },
        Action::ServicesStart | Action::ServicesStop | Action::ServicesRestart => {
            let (summary, what) = match action {
                Action::ServicesStart => ("Start a service.", "Start a runit service (sv start)"),
                Action::ServicesStop => (
                    "Stop a service unless Base keeps it up.",
                    "Stop a runit service (sv stop) until it is started again or the machine restarts",
                ),
                _ => (
                    "Restart a service unless Base keeps it up.",
                    "Stop a runit service and start it again (sv restart)",
                ),
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description: format!(
                    "{what} via Base's root helper behind Fulcrum's ask, with no password and no terminal. Fails if the service does not reach its new state within seven seconds, and sv is ended if it runs past 30 seconds; runit goes on trying either way, so services show says where it got. {}",
                    kept_up_note()
                ),
                mutates: true,
                needs_root: true,
                input_schema: service_name_input_schema("The service's name, as services list gives it."),
                output_schema: service_act_output_schema(),
            }
        }
        Action::ServicesEnable | Action::ServicesDisable => {
            let (summary, description, name) = if action == Action::ServicesEnable {
                (
                    "Turn a service on, now and each time the machine starts.",
                    format!(
                        "Turn on a runit service that a package put in {SERVICE_SOURCE_DIR}: it starts now, and each time the machine starts, via Base's root helper behind Fulcrum's ask. Use it for a service of a package software install added. An app of vendor-apps turns on its own. One that is on already is left on and started. If it does not start, the error says why and whether it is on: read it with services show, and turn it off with services disable if the person wants it gone."
                    ),
                    "The service's name, its folder in /etc/sv. A package often names it for its program: sshd, tailscaled.",
                )
            } else {
                (
                    "Turn a service off, now and for each start of the machine, unless Base keeps it up.",
                    format!(
                        "Stop a runit service and keep it from starting with the machine, via Base's root helper behind Fulcrum's ask. Its package stays installed. A service that does not stop stays on. To stop one only until the next start use services stop. {}",
                        kept_up_note()
                    ),
                    "The service's name, as services list gives it.",
                )
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description,
                mutates: true,
                needs_root: true,
                input_schema: service_name_input_schema(name),
                output_schema: service_act_output_schema(),
            }
        }
        Action::DiagnosticsCore => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Copy a core dump into home. Its contents may expose secrets to apps and the Agent.".to_string(),
            description: format!(
                "Copy one core dump from {CORES_DIR}, where Base keeps them for root alone, to ~/{CORES_IN_HOME}/<name>, written by the person's own account, which every program running as the person can read, the Agent among them, via Base's root helper behind Fulcrum's ask. The ask names the core, the program that dumped it, its size, and where the copy goes, and says that a core holds what its program held: a core of the shell, Fulcrum, the unlock helper, or the root helper may hold the person's password, and one of Lever, a harness, or the keyring's daemon values from the keyring. The socklog group, the person among it, may list {CORES_DIR}, and the system's log says when a program dumped core and where. A name that is not core.<program>.<process>.<time>, or a core that is not there, is invalid input, refused before any ask."
            ),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 96,
                        "description": "The core's name in the cores directory, as the system's log gives it: core.<program>.<process>.<time>."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "core": { "type": "string", "description": "The core's name." },
                    "program": { "type": "string", "description": "The program that dumped it, as its name says." },
                    "path": { "type": "string", "description": "Where the person's copy is." },
                    "bytes": { "type": "integer", "minimum": 0, "description": "How many bytes were copied." }
                },
                "required": ["core", "program", "path", "bytes"],
                "additionalProperties": false
            }),
        },
    }
}
