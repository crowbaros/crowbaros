use super::updates::{processes_schema, vendor_check_item_schema};
use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::vendor_apps::recipe::{Group, MAX_HOLDS};
use serde_json::{Value, json};

pub(super) enum Action {
    List,
    Show,
    Save,
    Install,
    Remove,
    Update,
    Check,
    Discard,
    AddWebsite,
    Next,
}

fn vendor_app_name_schema() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "pattern": "^[a-z0-9][a-z0-9._-]*$",
        "description": "App recipe name (lowercase letters, digits, '.', '_', '-', starting with a letter or digit; for example 'claude-code', 'codex', 'google-chrome', or 'tailscale')."
    })
}

fn root_command_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "argv": {
                "type": "array",
                "minItems": 1,
                "maxItems": crowbar_ipc::root_helper::MAX_COMMAND_ARGS,
                "items": { "type": "string" },
                "description": "Explicit executable path (or plain program name on root PATH) and arguments. Never a shell string. Supports {version} in install commands."
            },
            "cwd": {
                "type": "string",
                "description": "Absolute working directory (defaults to '/')."
            }
        },
        "required": ["argv"],
        "additionalProperties": false
    })
}

fn group_names() -> Vec<&'static str> {
    Group::ALL.iter().map(|group| group.as_str()).collect()
}

fn group_or_null_schema() -> Value {
    let mut names: Vec<Value> = group_names().into_iter().map(Value::from).collect();
    names.push(Value::Null);
    json!({ "type": ["string", "null"], "enum": names })
}

fn source_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["shipped", "person", "missing", "refused"],
        "description": "Whose recipe it is. For an installed app, 'missing' when it has none and 'refused' when its recipe_path cannot be used."
    })
}

fn vendor_app_summary_schema() -> Value {
    json!({
        "type": "object",
        "description": "What an app has none of is left out, such as the version of one that is not installed.",
        "properties": {
            "name": { "type": "string" },
            "title": { "type": "string" },
            "description": { "type": "string" },
            "kind": { "type": "string", "enum": ["download", "void", "web"] },
            "group": { "type": "string", "enum": group_names() },
            "maker": { "type": "string" },
            "format": { "type": "string", "enum": ["tarball", "appimage", "binary", "deb"] },
            "updates_itself": { "type": "boolean" },
            "needs_root": { "type": "boolean", "description": "Given where it is true: part of its install or removal needs root." },
            "source": source_schema(),
            "replaces_shipped": { "type": "boolean", "description": "Given where it is true." },
            "recipe_path": { "type": "string", "description": "Given unless CrowbarOS ships the recipe." },
            "origin": { "type": "string", "description": "Where a download's releases are, or a web app's host." },
            "packages": { "type": "array", "items": { "type": "string" }, "description": "The Void packages that are the app (kind void)." },
            "address": { "type": "string", "description": "The page a web app opens at." },
            "entry": { "type": "string" },
            "installed": { "type": "boolean" },
            "installed_path": { "type": "string", "description": "Its folder in the home. With installed false, the files root had in place are missing: install it again, or remove it." },
            "setup_unfinished": { "type": "boolean", "description": "Given where it is true: installed, and vendor-apps install does what is left of its setup." },
            "version": { "type": "string" },
            "version_error": { "type": "string" }
        },
        "required": ["name", "title", "description", "kind", "source", "installed"],
        "additionalProperties": false
    })
}

fn keeps_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string" },
            "bytes": { "type": ["integer", "null"], "minimum": 0, "description": "Null when the app is not installed or nothing is there." },
            "used_by": { "type": "array", "items": { "type": "string" }, "description": "Other installed apps that use it too, so it stays." }
        },
        "required": ["path", "bytes"],
        "additionalProperties": false
    })
}

fn latest_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "properties": {
            "release": { "type": "string" },
            "bytes": { "type": ["integer", "null"], "minimum": 0, "description": "The size of the download, where it is said." },
            "checksum_source": { "type": "string" },
            "taken_from": taken_from_schema("Where this release's files are."),
            "id": { "type": "string", "description": "Names the recipe, the release, its file and what checks it as they are told here. vendor-apps install takes it as release, to install nothing else." }
        },
        "required": ["release", "bytes", "checksum_source"],
        "additionalProperties": false
    })
}

fn system_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "description": "Files root puts in a folder only root can change, for an app that needs system access.",
        "properties": {
            "folder": { "type": ["string", "null"] },
            "release": { "type": ["string", "null"], "description": "The one release CrowbarOS lists, which an install takes." },
            "files": { "type": ["integer", "null"], "minimum": 0 },
            "programs": {
                "type": "array",
                "description": "Files that run in a group of their own.",
                "items": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "mode": { "type": "string" },
                        "group": { "type": "string" }
                    },
                    "required": ["path", "mode", "group"],
                    "additionalProperties": false
                }
            },
            "groups": { "type": "array", "items": { "type": "string" } },
            "in_place": { "type": ["string", "null"], "description": "The release there now." },
            "changing": { "type": "boolean" },
            "error": { "type": ["string", "null"], "description": "Why part of this is not known. A null in_place then says nothing." }
        },
        "required": ["folder", "release", "files", "programs", "groups", "in_place", "changing", "error"],
        "additionalProperties": false
    })
}

fn taken_from_schema(says: &str) -> Value {
    let package = json!({
        "type": "object",
        "properties": { "name": { "type": "string" }, "suite": { "type": "string" }, "component": { "type": "string" } },
        "required": ["name", "suite", "component"],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "description": says,
        "properties": {
            "address": { "type": "string", "description": "The GitHub repository, the folder on a site, the apt repository or the release manifest." },
            "package": package,
            "checksum": { "type": "string", "description": "The folder of the checksum's file, where it is elsewhere." },
            "latest": { "type": "string", "description": "The folder of the file that names the latest version, where it is another one." },
            "file": { "type": "string", "description": "The file itself, where the release names one elsewhere." },
            "redirects": { "type": "array", "items": { "type": "string" }, "description": "The other hosts that may be led to." }
        },
        "required": ["address"],
        "additionalProperties": false
    })
}

fn held_schema() -> Value {
    json!({
        "type": "object",
        "description": "Given for a recipe of the person's own that no update uses until vendor-apps install does: it changed since the app was installed (recipe_changed), it is not noted which one that was with (recipe_not_noted), or its release names a file in a place that was not named then (release_moved, found with release alone).",
        "properties": {
            "why": { "type": "string", "enum": ["recipe_changed", "recipe_not_noted", "release_moved"] },
            "taken_from": taken_from_schema("Where installing it again takes the files from.")
        },
        "required": ["why", "taken_from"],
        "additionalProperties": false
    })
}

fn setup_schema() -> Value {
    let names = |says: &str| json!({ "type": "array", "items": { "type": "string" }, "description": says });
    json!({
        "type": ["object", "null"],
        "description": "What an app of Void's packages (kind void) needs of the system besides them.",
        "properties": {
            "unfinished": { "type": "boolean", "description": "Installed, and part of this is not done. vendor-apps install does what is left, behind one ask." },
            "services": names("The services an install turns on."),
            "services_off": names("Those that are off, or on and not running."),
            "turns_off": names("Those removing the app turns off."),
            "needed_by": names("Why it cannot be removed: the packages that need it, or CrowbarOS."),
            "stays": { "type": ["string", "null"], "description": "What a removal leaves on the machine outside the home, such as a sign-in. Tell the person." }
        },
        "required": ["unfinished", "services", "services_off", "turns_off", "needed_by", "stays"],
        "additionalProperties": false
    })
}

fn next_step_schema(says: &str) -> Value {
    json!({
        "type": ["object", "null"],
        "description": says,
        "properties": { "label": { "type": "string" }, "says": { "type": "string" } },
        "required": ["label", "says"],
        "additionalProperties": false
    })
}

fn vendor_app_details_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "title": { "type": "string" },
            "description": { "type": "string" },
            "kind": { "type": "string", "enum": ["download", "void", "web"] },
            "group": group_or_null_schema(),
            "maker": { "type": ["string", "null"] },
            "about": { "type": ["string", "null"] },
            "notes": { "type": "array", "items": { "type": "string" } },
            "homepage": { "type": ["string", "null"] },
            "format": { "type": ["string", "null"], "enum": ["tarball", "appimage", "binary", "deb", null] },
            "updates_itself": { "type": ["boolean", "null"] },
            "needs_root": { "type": "boolean" },
            "source": source_schema(),
            "replaces_shipped": { "type": "boolean" },
            "recipe_path": { "type": ["string", "null"] },
            "recipe_error": { "type": ["string", "null"], "description": "Why the recipe at recipe_path cannot be used. Correct a mistake in that file; do not write a new one over it." },
            "toml": { "type": ["string", "null"] },
            "origin": { "type": ["string", "null"] },
            "taken_from": taken_from_schema("Where an installed download came from, or where its recipe takes it from."),
            "commands": { "type": "array", "items": { "type": "string" }, "description": "The recipe's commands that run as the person, but for one that only asks for the version." },
            "commands_added": { "type": "array", "items": { "type": "string" }, "description": "The commands that installing it adds for the person." },
            "held": held_schema(),
            "address": { "type": "string", "description": "The page a web app opens at. Only a web app has one." },
            "entry": { "type": ["string", "null"] },
            "installed": { "type": "boolean" },
            "version": { "type": ["string", "null"] },
            "version_error": { "type": ["string", "null"] },
            "running": processes_schema("An installed app's own processes running now, which an update would replace the program of."),
            "installed_path": { "type": ["string", "null"], "description": "Its folder in the home. With installed false, the files root had in place are missing: install it again, or remove it." },
            "links": { "type": "object", "additionalProperties": { "type": "string" } },
            "creates": { "type": "array", "items": { "type": "string" } },
            "root_packages": { "type": "array", "items": { "type": "string" } },
            "root_install": { "type": "array", "items": root_command_schema() },
            "root_remove": { "type": "array", "items": root_command_schema() },
            "system": system_schema(),
            "missing_packages": { "type": "array", "items": { "type": "string" }, "description": "The root_packages that are not installed, which an install adds." },
            "missing_packages_bytes": { "type": ["integer", "null"], "minimum": 0, "description": "The room those take once installed, with what they need. Given with release true, where Void's index says it." },
            "removes_packages": { "type": "array", "items": { "type": "string" }, "description": "The Void packages removing the app takes too: those installed for it and those of its own that need it." },
            "removes_packages_error": { "type": ["string", "null"], "description": "Why it is not known which packages go, so none does." },
            "keeps": { "type": "array", "items": keeps_schema() },
            "trash_error": { "type": ["string", "null"], "description": "Why remove with trash is refused, such as a recipe that cannot be read. Do not offer it, and do not delete the paths another way." },
            "trash_waits_for": processes_schema("What must be closed before remove with trash, which is refused until then."),
            "work": { "type": "array", "items": { "type": "string" }, "description": "Folders where the person's own work can be, such as git worktrees. Of an installed app, those with something in them. Never offer to delete them with the app." },
            "holds": { "type": ["string", "null"] },
            "setup": setup_schema(),
            "next": next_step_schema("The step left to the person once it is installed, such as signing in. vendor-apps next says whether it is done."),
            "latest": latest_schema(),
            "latest_error": { "type": ["string", "null"], "description": "Why the release asked for cannot be had." }
        },
        "required": [
            "name",
            "title",
            "description",
            "kind",
            "group",
            "maker",
            "about",
            "notes",
            "homepage",
            "format",
            "updates_itself",
            "needs_root",
            "source",
            "replaces_shipped",
            "recipe_path",
            "recipe_error",
            "toml",
            "origin",
            "entry",
            "installed",
            "version",
            "version_error",
            "installed_path",
            "links",
            "creates",
            "root_packages",
            "root_install",
            "root_remove",
            "system",
            "missing_packages",
            "missing_packages_bytes",
            "removes_packages",
            "removes_packages_error",
            "keeps",
            "trash_error",
            "work",
            "holds",
            "setup",
            "next",
            "latest",
            "latest_error"
        ],
        "additionalProperties": false
    })
}

fn install_result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "origin": { "type": "string" },
            "release": { "type": ["string", "null"], "description": "Null for any app but a download, as are the file and its checksums." },
            "asset": { "type": ["string", "null"] },
            "sha256": { "type": ["string", "null"] },
            "sha512": { "type": ["string", "null"] },
            "installed_path": { "type": ["string", "null"], "description": "Null for an app of Void's packages." },
            "version": { "type": ["string", "null"] },
            "links": { "type": "array", "items": { "type": "string" } },
            "desktop_entries": { "type": "array", "items": { "type": "string" } },
            "root_acts_ran": { "type": "integer", "minimum": 0 },
            "next": next_step_schema("The step left to the person now. Tell them, and run vendor-apps next with begin=true for the page it goes on at.")
        },
        "required": [
            "name",
            "origin",
            "release",
            "asset",
            "sha256",
            "sha512",
            "installed_path",
            "version",
            "links",
            "desktop_entries",
            "root_acts_ran"
        ],
        "additionalProperties": false
    })
}

fn vendor_app_save_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": vendor_app_name_schema(),
            "recipe": {
                "type": "object",
                "description": "The recipe as an object.",
                "properties": {
                    "description": { "type": "string", "maxLength": 80, "description": "One line that says what the app is, without its name (e.g. 'Send files to nearby devices')." },
                    "app": {
                        "type": "object",
                        "description": "What people see of the app. Always give it.",
                        "properties": {
                            "name": { "type": "string", "maxLength": 40, "description": "The app's name as people know it (e.g. 'LocalSend')." },
                            "group": { "type": "string", "enum": group_names() },
                            "maker": { "type": "string", "maxLength": 40, "description": "Who publishes this release." },
                            "about": { "type": "string", "maxLength": 600, "description": "Only what the description leaves out. A blank line starts a paragraph." },
                            "notes": { "type": "array", "maxItems": 3, "items": { "type": "string", "maxLength": 160 }, "description": "What to know before installing it, such as what does not work." },
                            "words": { "type": "array", "maxItems": 12, "items": { "type": "string", "minLength": 2, "maxLength": 24 }, "description": "Lowercase search words its name and description lack." },
                            "homepage": { "type": "string", "description": "The app's own https page." }
                        },
                        "required": ["name"],
                        "additionalProperties": false
                    },
                    "format": {
                        "type": "string",
                        "enum": ["tarball", "appimage", "binary", "deb"],
                        "description": "Release archive/file format: tarball (.tar.gz, or .tar.zst where the name ends in .zst), appimage (kept whole, FUSE mounted), binary (single file or .zst), or deb (unpacked from an apt repo, no scripts run)."
                    },
                    "updates_itself": {
                        "type": "boolean",
                        "description": "True if the app updates itself (must be false for deb)."
                    },
                    "version": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Command that prints the installed version: the program and one of --version, -V, -v, -version or version (e.g. ['codex', '--version']). Omit for appimage."
                    },
                    "version_env": {
                        "type": "object",
                        "description": "Optional environment variables for the version command, when it would otherwise report something else, such as a server it finds (e.g. {'OLLAMA_HOST': '127.0.0.1:1'}). Each name is at most 64 bytes, and each value 1024.",
                        "maxProperties": crate::vendor_apps::recipe::MAX_VERSION_ENV,
                        "additionalProperties": { "type": "string" }
                    },
                    "origin": {
                        "type": "object",
                        "description": "Exactly one of github ('owner/repo'), url (+ latest or tag), apt (+ suite, component, package), or manifests (a folder of per-machine JSON release manifests, each giving version, url, and sha512 or sha256).",
                        "properties": {
                            "github": { "type": "string" },
                            "url": { "type": "string", "description": "HTTPS base URL on the vendor's site, never on GitHub, whose releases github takes." },
                            "latest": { "type": "string", "description": "Path under url holding the latest version string." },
                            "apt": { "type": "string", "description": "HTTPS base URL of an apt repository (format='deb' only)." },
                            "suite": { "type": "string", "description": "Apt suite (e.g. 'stable')." },
                            "component": { "type": "string", "description": "Apt component (e.g. 'main')." },
                            "package": { "type": "string", "description": "Debian package name in the apt index." },
                            "manifests": { "type": "string", "description": "HTTPS address of that folder; assets names each machine's manifest under it." },
                            "tag": { "type": "string", "description": "Optional pinned release tag or version." },
                            "redirects": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Other hosts the origin may redirect to, each spelled out as host or host:port (e.g. 'downloads.example.org'), never a pattern. A redirect to any other host is refused; GitHub's own file hosts need no entry with github. Name a host only when the vendor's own site redirects to it."
                            }
                        },
                        "additionalProperties": false
                    },
                    "assets": {
                        "type": "object",
                        "description": "Map of machine ('x86_64', 'aarch64', 'x86_64-musl', 'aarch64-musl') to release asset filename/path (or Debian arch like 'amd64' for apt, or the machine's manifest path under origin.manifests). {version} stands for the release's tag, such as v1.2.0, and {version-no-v} for it without a leading v. Use one wherever the name holds the version, since a name that spells it out fits no later release.",
                        "additionalProperties": { "type": "string" }
                    },
                    "checksum": {
                        "type": "object",
                        "description": "How the download is verified: source='github-digest', 'apt', 'sums' (with file), 'manifest' (with file and dot-separated field string or per-machine map), each a SHA-256, or 'manifests' (the SHA-512 or SHA-256 the machine's release manifest gives, with origin.manifests only).",
                        "properties": {
                            "source": { "type": "string", "enum": ["github-digest", "sums", "manifest", "apt", "manifests"] },
                            "file": { "type": "string" },
                            "field": {
                                "oneOf": [
                                    { "type": "string" },
                                    { "type": "object", "additionalProperties": { "type": "string" } }
                                ]
                            }
                        },
                        "required": ["source"],
                        "additionalProperties": false
                    },
                    "links": {
                        "type": "object",
                        "description": "Programs to symlink into ~/.local/bin (command name -> relative path in app folder; supports {arch}). Omit for appimage.",
                        "additionalProperties": { "type": "string" }
                    },
                    "install": {
                        "type": "object",
                        "description": "Optional vendor install step run as the person after SHA-256 verification (not allowed for appimage or deb).",
                        "properties": {
                            "run": { "type": "array", "minItems": 1, "items": { "type": "string" } },
                            "creates": { "type": "array", "minItems": 1, "items": { "type": "string" } }
                        },
                        "required": ["run", "creates"],
                        "additionalProperties": false
                    },
                    "desktop": {
                        "type": "object",
                        "description": "Launcher entry and icon settings for appimage, deb, or tarball.",
                        "properties": {
                            "entry": { "type": "string", "description": "The app's desktop entry: a filename at an AppImage's top or in a deb's usr/share/applications (e.g. 't3code.desktop'), or for a deb or tarball a path in the app's folder (e.g. 'usr/share/spotify/spotify.desktop'). Required for a tarball." },
                            "app_id": { "type": "string", "description": "Wayland application ID of the app's windows, when its desktop entry's StartupWMClass is missing or names another." },
                            "icon_file": { "type": "string", "description": "Square PNG filename beside an AppImage recipe to supply its launcher icon." },
                            "terminal": { "type": "string", "description": "Display name for a DwarFS terminal AppImage without self-updates. Use instead of entry." },
                            "icons": { "type": "string", "description": "For deb or tarball: relative icon path pattern containing {size}." }
                        },
                        "additionalProperties": false
                    },
                    "start": {
                        "type": "object",
                        "description": "Optional, for deb with desktop only: a program Base ships in /usr/local/lib/crowbaros/start that starts the app in place of its own program.",
                        "properties": {
                            "with": { "type": "string", "description": "The program's name in that folder." },
                            "actions": {
                                "type": "array",
                                "description": "Actions added to the app's launcher entry.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "id": { "type": "string" },
                                        "name": { "type": "string", "description": "What the launcher calls it." },
                                        "argument": { "type": "string", "description": "The one option the action starts the program with." }
                                    },
                                    "required": ["id", "name", "argument"],
                                    "additionalProperties": false
                                }
                            }
                        },
                        "required": ["with"],
                        "additionalProperties": false
                    },
                    "remove": {
                        "type": "object",
                        "description": "Optional: what removing the app runs first, and what the app keeps of its own.",
                        "properties": {
                            "before": {
                                "type": "array",
                                "minItems": 1,
                                "items": { "type": "string" },
                                "description": "Command run as the person before the app's files are removed, such as one that stops the app's own background server. Its first word is a program in links, or one install.creates makes in .local/bin."
                            },
                            "keeps": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "What the app keeps of its own, as dot paths from the home (e.g. '.config/Slack'). Removing leaves them. Never a folder the person's work can be in."
                            },
                            "work": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Where the person's work can be beside keeps (e.g. '.codex/worktrees')."
                            },
                            "holds": {
                                "type": "string",
                                "maxLength": MAX_HOLDS,
                                "description": "One line that names what of the person's is in keeps, all of it (e.g. 'settings, sign-in and unsent messages')."
                            }
                        },
                        "additionalProperties": false
                    },
                    "root": {
                        "type": "object",
                        "description": "Optional Void packages. A saved recipe runs no other command as root.",
                        "properties": {
                            "packages": {
                                "type": "array",
                                "maxItems": crowbar_ipc::root_helper::MAX_PACKAGES_PER_ACT,
                                "items": { "type": "string" },
                                "description": "Void XBPS packages the app needs, installed via software install before the vendor app. Those XBPS already has are left out, so they raise no ask."
                            }
                        },
                        "additionalProperties": false
                    },
                    "signature": {
                        "type": "object",
                        "description": "Optional release signature metadata."
                    }
                },
                "required": ["description", "format", "updates_itself", "origin", "assets", "checksum"],
                "additionalProperties": false
            },
            "toml": {
                "type": "string",
                "description": "The recipe as TOML text."
            },
            "check_release": {
                "type": "boolean",
                "description": "Look up the live release, asset and checksum before saving."
            }
        },
        "required": ["name"],
        "additionalProperties": false
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    match action {
        Action::List => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List the apps of the catalog, some from Void's packages, and which are installed. Look here first to install an app.".to_string(),
            description: format!("List every app with a recipe that CrowbarOS ships ({}) or the person created (~/{}/recipes), with its kind: a download from its vendor (download, such as google-chrome), an app of Void's packages (void, such as tailscale) or a website (web). Each has its name for people (title), what it is, its group and maker, the launcher entry it has or gets (entry, for apps start), whether it is installed and its reported version. What an app has none of is left out of its entry in the list. Runs as the person with no root and no ask. Look here first to install an app, also one Void has. For an app that neither this nor software search has, create a recipe with vendor-apps save.", crate::vendor_apps::recipe::SHIPPED_RECIPES_DIR, crowbar_fs::PERSON_CONFIG_DIR),
            mutates: false,
            needs_root: false,
            input_schema: empty_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "apps": {
                        "type": "array",
                        "items": vendor_app_summary_schema()
                    },
                    "warnings": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "required": ["apps"],
                "additionalProperties": false
            }),
        },
        Action::Show => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show one app's recipe, version, and root acts.".to_string(),
            description: "Show full details for one vendor app or recipe by name, including what people are told about it, its recipe TOML, origin, format, installed version, links, install-step paths, any root acts, what its recipe says removing it leaves in home (keeps with sizes, holds, work), and the Void packages an install adds or a removal takes. With release=true it also looks up the latest release and its size. Empty keeps means none is recorded, not that nothing stays. Useful before installing or when inspecting an existing shipped recipe (such as claude-code or codex) as a template for vendor-apps save. Runs as the person with no root and no ask.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema(),
                    "release": {
                        "type": "boolean",
                        "description": "Also look up the latest release at its origin, which reads the network."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: vendor_app_details_schema(),
        },
        Action::Save => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Create or update a person's vendor-app recipe.".to_string(),
            description: format!("Validate and save a vendor-app recipe in ~/{}/recipes/<name>.toml so vendor-apps install, update, remove, and Software can manage the app. Pass either a structured 'recipe' object (matching the schema below) or raw 'toml' text, never both. Set check_release=true to verify the upstream release, asset for this machine, and its checksum (a SHA-256, or the SHA-512 a release manifest gives) against the vendor's origin before saving. A person's recipe takes precedence over a shipped recipe of the same name. It is refused when a command or launcher entry it adds has a name this system has, or when another kind of app is installed under its name. It installs nothing, and its [root] may name packages alone. Runs as the person with no root and no ask.", crowbar_fs::PERSON_CONFIG_DIR),
            mutates: true,
            needs_root: false,
            input_schema: vendor_app_save_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "path": { "type": "string" },
                    "replaces_shipped": { "type": "boolean" },
                    "needs_root": { "type": "boolean" },
                    "toml": { "type": "string" },
                    "checked_release": {
                        "type": ["object", "null"],
                        "properties": {
                            "origin": { "type": "string" },
                            "release": { "type": "string" },
                            "asset": { "type": "string" },
                            "sha256": { "type": "string" },
                            "sha512": { "type": "string" },
                            "checksum_source": { "type": "string" }
                        },
                        "required": ["origin", "release", "asset", "checksum_source"],
                        "additionalProperties": false
                    }
                },
                "required": ["name", "path", "replaces_shipped", "needs_root", "toml"],
                "additionalProperties": false
            }),
        },
        Action::Install => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Install an app from the catalog and set it up, which may require acts as root.".to_string(),
            description: "Install an app by its recipe name (for example antigravity-cli, claude-code, codex, google-chrome, t3-code, or a recipe created with vendor-apps save). A web app (kind web) gets a window of its own in the person's browser and downloads at most its icon. An app of Void's packages (kind void), such as tailscale, is installed by XBPS, its services are turned on and its setup commands run, all behind one Fulcrum ask, and next in the result is the step left to the person. Where setup_unfinished is true, installing it again does what is left and no more. For any other app, downloads the vendor's release, verifies its SHA-256 (or the SHA-512 a release manifest gives), and places the app in ~/.local/share/crowbaros/apps/<name>/ as the person. If the recipe declares [root] acts, those still needed go to Base's root helper behind one Fulcrum ask once the file is downloaded and checked, before anything in home changes. A refusal runs nothing. Void packages already installed are left out. With no root act left, there is no ask.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema(),
                    "revision": {
                        "type": "string",
                        "minLength": 64,
                        "maxLength": 64,
                        "description": "The SHA-256, in hex, of the recipe file as it was read. The install is refused when the recipe has changed since."
                    },
                    "release": {
                        "type": "string",
                        "minLength": 64,
                        "maxLength": 64,
                        "description": "The id of latest that vendor-apps show gave with release. The install is refused when the release is another one now, or names another file."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: install_result_schema(),
        },
        Action::AddWebsite => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Install a website as an app with its own window and launcher entry.".to_string(),
            description: "Install any https website as an app: its own window, icon and launcher entry, opened in the person's default browser when that is built on Chromium and otherwise in Chromium, with their sign-ins. The site's name and icon are read from it unless given. An address on the person's own network is never read, so it takes its name from the address. A website the catalog has (kind web in vendor-apps list) is refused with the name to install instead. The result's name is what vendor-apps remove takes. The browser keeps the site's data after that. Runs as the person with no root and no ask. Only add a website the person asked for.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "address": { "type": "string", "description": "The page it opens at, such as 'calendar.google.com'." },
                    "name": { "type": "string", "maxLength": 40, "description": "What to call it. Leave out to use the site's own name." },
                    "icon": { "type": "string", "description": "Full path of a PNG or SVG file. Never give an SVG that came from a website: drawing it has no time limit. Leave out to use the site's own icon." }
                },
                "required": ["address"],
                "additionalProperties": false
            }),
            output_schema: install_result_schema(),
        },
        Action::Next => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "See whether the step after an app's install is done, or begin it.".to_string(),
            description: "Some apps leave one step to the person once they are installed, such as Tailscale's sign-in (next in vendor-apps show). This says whether that step is done. With begin=true, and the step not done, it also begins it and returns the page's address in link. Give the person the link or open it for them. The step is theirs: never sign in for them. It is done once this says so. Runs a program of the app as the person, with no root and no ask, and can take up to 30 seconds. An app that is not installed, or whose setup is unfinished, has to be installed first. Where beginning fails and says to install it again, vendor-apps install repeats its setup.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema(),
                    "begin": { "type": "boolean", "description": "Begin the step where it is not done, for its link." }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "done": { "type": "boolean" },
                    "link": { "type": ["string", "null"], "description": "The https address the step goes on at, once begun." }
                },
                "required": ["name", "done", "link"],
                "additionalProperties": false
            }),
        },
        Action::Remove => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Remove an app of the catalog, keeping its settings unless told otherwise. Removal may require acts as root.".to_string(),
            description: "Remove an installed app. For a web app its launcher entry and icon go, and a recipe the person had of it, while the browser keeps the site's data and sign-in: tell the person. For an app of Void's packages, the services it turned on are turned off and its packages removed, behind one ask. What was there before stays, except the parts of the app that need its own package: they go with it, so name what removes_packages of show lists first. The stays of the result says what else is left on the machine, such as a sign-in: tell the person. It is refused while another package needs the app. For any other, remove its files, ~/.local/bin links, vendor install-step paths, and launcher entries while keeping the app's own settings and sign-in data in home. Void packages installed for it that nothing else needs go too. They and any root removal commands it recorded run through Base's root helper behind one Fulcrum ask first, and nothing is removed on a refusal. A recipe's remove.before step (such as stopping the app's own background server) then runs as the person. The result names the app's own processes still running (still_running) and what it keeps in home with sizes (kept); nothing stops or deletes those. With trash=true what it keeps goes to the Trash instead, once the rest is gone, except what another app uses too (used_by). That is refused while the app runs. Pass it only when the person chose it, after telling them what holds says. Folders in work can hold the person's own work: never delete them as the app's.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema(),
                    "trash": {
                        "type": "boolean",
                        "description": "Move the app's own settings and data to the Trash too. Only when the person chose that."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "removed_path": { "type": ["string", "null"], "description": "Null for an app of Void's packages." },
                    "removed_links": { "type": "array", "items": { "type": "string" } },
                    "removed_creates": { "type": "array", "items": { "type": "string" } },
                    "removed_desktop_files": { "type": "integer", "minimum": 0 },
                    "removed_recipe": { "type": ["string", "null"], "description": "The person's own recipe of a web app, which went with it." },
                    "root_acts_ran": { "type": "integer", "minimum": 0 },
                    "still_running": processes_schema("The app's own processes still running, from its folder or what it alone keeps. With a kept_error, from its folder only. Nothing stops them."),
                    "kept": {
                        "type": "array",
                        "description": "What the app keeps of its own in the home, left there, with its size.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" },
                                "bytes": { "type": "integer", "minimum": 0 },
                                "used_by": { "type": "array", "items": { "type": "string" }, "description": "Other installed apps that use it too. Leave it." }
                            },
                            "required": ["path", "bytes"],
                            "additionalProperties": false
                        }
                    },
                    "kept_error": {
                        "type": ["string", "null"],
                        "description": "Why it is not known whether the kept paths are this app's alone. Delete none of them then."
                    },
                    "holds": {
                        "type": ["string", "null"],
                        "description": "What the kept paths can hold, such as text never saved to a file."
                    },
                    "work": {
                        "type": "array",
                        "description": "Folders left in the home where the person's own work can be, such as git worktrees.",
                        "items": { "type": "string" }
                    },
                    "removed_packages": {
                        "type": "array",
                        "description": "The Void packages that went with the app.",
                        "items": { "type": "string" }
                    },
                    "turned_off": {
                        "type": "array",
                        "description": "The services that were turned off.",
                        "items": { "type": "string" }
                    },
                    "stays": { "type": "string", "description": "What is left on the machine outside the home, such as a sign-in. Tell the person." },
                    "trashed": {
                        "type": "array",
                        "description": "What was moved to the Trash, by the full path it had.",
                        "items": { "type": "string" }
                    }
                },
                "required": [
                    "name",
                    "removed_path",
                    "removed_links",
                    "removed_creates",
                    "removed_desktop_files",
                    "removed_recipe",
                    "root_acts_ran",
                    "still_running",
                    "kept",
                    "kept_error",
                    "holds",
                    "work",
                    "removed_packages",
                    "trashed"
                ],
                "additionalProperties": false
            }),
        },
        Action::Update => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Update vendor apps that do not update themselves. Recipes may require acts as root.".to_string(),
            description: "Check installed vendor apps (or only the recipes listed in 'names') against their upstream releases and install newer versions for apps that do not update themselves. Apps with updates_itself=true are skipped, a web app has nothing to update, and an app of Void's packages updates with the system. An app is left as it is once the person's own recipe is another one than it was installed with, or its release names a file in a place that was not named then. If an app's recipe declares [root] acts and needs an update, those still needed run behind one Fulcrum ask once the release is downloaded and checked: Void packages already installed are left out, and with nothing left there is no ask. To bring the whole machine up to date use 'software update-everything'.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "names": {
                        "type": "array",
                        "items": vendor_app_name_schema(),
                        "description": "Optional list of installed vendor-app recipe names to update. Omit or pass [] to check all installed vendor apps."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "results": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "status": {
                                    "type": "string",
                                    "enum": ["updated", "up_to_date", "updates_itself", "nothing_to_update", "with_system", "skipped", "failed"]
                                },
                                "release": { "type": ["string", "null"] },
                                "version": { "type": ["string", "null"] },
                                "message": { "type": ["string", "null"] },
                                "root_acts_ran": { "type": "integer", "minimum": 0 }
                            },
                            "required": ["name", "status", "root_acts_ran"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["results"],
                "additionalProperties": false
            }),
        },
        Action::Discard => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Move a recipe of the person's own that is not installed to the Trash.".to_string(),
            description: format!("Move a recipe saved in ~/{}/recipes and its icon to the Trash, for an app that is not installed. A shipped recipe it took the place of is used again. A recipe CrowbarOS ships and one of an installed app are refused. Runs as the person with no root and no ask.", crowbar_fs::PERSON_CONFIG_DIR),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema()
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "path": { "type": "string", "description": "The recipe file that was removed." }
                },
                "required": ["name", "path"],
                "additionalProperties": false
            }),
        },
        Action::Check => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Check installed vendor apps for newer releases, installing nothing.".to_string(),
            description: "Look up the latest release of each installed vendor app (or only the recipes listed in 'names') the way 'vendor-apps update' does, and install nothing: no release file is downloaded and no root act runs. Each result says whether a release is available, the app is up to date, it updates itself (and was not looked up), it is a website with nothing to update or an app of Void's packages, which updates with the system (each only when named), its vendor could not be reached, the release found could not be used, or no update takes it (held): it waits to be installed again, or its recipe is gone or cannot be used, as message says why. An app with a release available lists its own processes running now.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "names": {
                        "type": "array",
                        "items": vendor_app_name_schema(),
                        "description": "Optional list of installed vendor-app recipe names to check. Omit or pass [] to check all installed vendor apps."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "results": {
                        "type": "array",
                        "items": vendor_check_item_schema()
                    }
                },
                "required": ["results"],
                "additionalProperties": false
            }),
        },
    }
}
