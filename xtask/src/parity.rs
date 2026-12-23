// SPDX-License-Identifier: MIT
//! The parity rules (Milestone 4 spec #548, Testing Decision 3),
//! read from the sources of every app and of Base's launcher.
//!
//! They fail when an app, the shell, or Base's launcher writes a setting or
//! runs a system command with code of its own where an OS action, or a
//! function of an action's module, exists in `crowbar-actions`. The apps are
//! the `apps/*` members of the root workspace, read from its manifest, so a
//! new app is covered from the day it joins ([`desktop_surfaces`]).
//!
//! ## Extending the rules for a new slice
//!
//! Add one [`ParityRule`] entry to [`COVERED_SURFACES`] naming:
//! 1. `surface`: the page or app covered;
//! 2. `actions`: the variants of `crowbar-actions`' `ActionId` covering it,
//!    by name;
//! 3. `required_calls`: the production file(s) that must call
//!    `crowbar-actions`, each with the functions it must call, by their
//!    full paths;
//! 4. `forbidden_writes`: `(scan, forbidden_tokens)` pairs catching direct file
//!    writes, bridge ops, or shell commands in production Rust source
//!    (non-`#[cfg(test)]`), across every desktop surface or in named paths;
//! 5. `forbidden_files`: deleted legacy modules that must not reappear;
//! 6. `only_options`: a file that still runs a command itself, and the only
//!    command-line options its production source may spell, which may be
//!    none.
//!
//! [`action_errors`] holds every variant of `ActionId`, read from
//! `crowbar-actions`' source, to a rule in [`COVERED_SURFACES`], and every
//! action a rule names to a variant.
//!
//! A bypass that stays for now is an [`Exception`] in [`EXCEPTIONS`], which
//! names the app, the rule, the file, the token, and what the file does itself.
//! [`stale_exception_errors`] fails once the bypass is gone.
//!
//! A forbidden token is spelled where a string literal holds it, as the
//! source has the literal between and with its quotes, or where the code
//! itself is the token, whatever space stands between its parts. A name at
//! either end of a token may be the end or the start of a longer one.
//! Comments and test code are not read.
//!
//! A required call is a call ([`makes_call`]): the function's path, as it
//! is written in full or through a `use` of the file that brings the
//! function, its module, or a name for either into scope, followed by its
//! arguments, or handed alone as an argument of another call that makes
//! it. A `use` item calls nothing, so a file that keeps its import and
//! drops the call fails the rule.

use std::{collections::BTreeSet, path::Path};

use crate::{
    manifests,
    modules::use_tree_imports,
    source::{Token, code_tokens, group_end, item_end, read_code, read_sources, spells},
};

/// One surface (a Studio Settings page, Software, Monitor, or the shell) whose
/// settings or system acts are covered by `crowbar-actions`.
struct ParityRule {
    /// Human-readable name of the covered page or app.
    surface: &'static str,
    /// The variants of `crowbar-actions`' `ActionId` that cover this surface.
    actions: &'static [&'static str],
    /// `(repo_relative_file, required_calls)` proving the surface delegates
    /// to `crowbar-actions` in production code: each the full path of a
    /// function, or of a value a function is given, that the file's code
    /// must call or hand on ([`makes_call`]).
    required_calls: &'static [(&'static str, &'static [&'static str])],
    /// `(scan, forbidden_tokens)` pairs scanned across production
    /// (non-`#[cfg(test)]`) Rust source.
    forbidden_writes: &'static [(Scan, &'static [&'static str])],
    /// Legacy files deleted when the surface moved onto actions.
    forbidden_files: &'static [&'static str],
    /// `(repo_relative_file, options)`: the only command-line options the
    /// file's production source may spell. Any other string literal there
    /// that starts with `-` is a violation no exception excuses.
    only_options: &'static [(&'static str, &'static [&'static str])],
}

/// Where a rule looks for its forbidden tokens.
enum Scan {
    /// Every app's source and the launcher's: [`desktop_surfaces`].
    EveryDesktopSurface,
    /// These files or directories alone, relative to the repository.
    Only(&'static [&'static str]),
}

/// The source of Base's launcher, which acts for the shell.
const LAUNCHER_SOURCE: &str = "base/launcher/src";

/// The sources of `crowbar-actions`, where `ActionId` is declared.
const ACTIONS_SOURCE: &str = "libs/crowbar-actions/src";

/// The type of `crowbar-actions` whose variants are the OS actions.
const ACTION_IDS: &str = "ActionId";

/// The `src` directory of every `apps/*` member of the workspace whose
/// manifest is `manifest` under `repo_root`, expanding member glob patterns
/// as Cargo does, and of Base's launcher.
fn desktop_surfaces(repo_root: &Path, manifest: &toml::Table) -> Result<Vec<String>, String> {
    let members = manifests::workspace_members(repo_root, manifest)?;
    let mut surfaces: Vec<String> = members
        .into_iter()
        .filter(|member| member.starts_with("apps/"))
        .map(|member| format!("{member}/src"))
        .collect();
    if surfaces.is_empty() {
        return Err("the workspace manifest lists no apps/* member".to_owned());
    }
    surfaces.push(LAUNCHER_SOURCE.to_owned());
    Ok(surfaces)
}

/// A bypass that stays for now: one file of one app that trips one rule. The
/// rule holds every other file to it.
struct Exception {
    /// The app that bypasses.
    surface: &'static str,
    /// The `surface` of the [`ParityRule`] it trips.
    rule: &'static str,
    /// The file that holds the bypass, relative to the repository.
    file: &'static str,
    /// The forbidden token found there.
    token: &'static str,
    /// What the file does with code of its own.
    bypasses: &'static str,
}

impl Exception {
    fn excuses(&self, bypass: &Bypass) -> bool {
        self.rule == bypass.rule && self.file == bypass.file && self.token == bypass.token
    }
}

/// Every bypass that stays for now.
const EXCEPTIONS: &[Exception] = &[Exception {
    surface: "Packages",
    rule: "Software — Packages",
    file: "apps/software/src/lib.rs",
    token: "InventoryQuery",
    bypasses: "It lists the installed packages, and the ones installed by hand, by running the two commands `crowbar_actions::software::InventoryQuery` builds. No action lists what is installed. The rule lets the file build no command of its own and spell no command-line option, and lets no file of the app name the query program.",
}];

/// A forbidden token found in the production source of a file a rule scans.
struct Bypass {
    rule: &'static str,
    file: String,
    token: &'static str,
}

impl std::fmt::Display for Bypass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}: contains forbidden direct-write/command token '{}'",
            self.rule, self.file, self.token
        )
    }
}

/// Single source of truth listing every page or app covered by OS actions.
const COVERED_SURFACES: &[ParityRule] = &[
    ParityRule {
        surface: "Viewer",
        actions: &[
            "ViewerInfo",
            "ViewerFrame",
            "ViewerPage",
            "ViewerText",
            "ViewerOpen",
            "ViewerCompare",
            "ViewerJump",
        ],
        required_calls: &[
            (
                "apps/viewer/src/headless.rs",
                &["crowbar_actions::viewer::validate_read"],
            ),
            (
                "apps/shell/src/drawer/render/viewer.rs",
                &["crowbar_actions::viewer::inspect"],
            ),
            ("base/launcher/src/main.rs", &["crowbar_actions::viewer::launch_person"]),
        ],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["Command::new(\"crowbaros-viewer\")"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Transfer",
        actions: &["TransferStatus", "TransferSet", "TransferDevices", "TransferSend"],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["transfer.json", "/api/localsend/v2/"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Screen recording",
        actions: &[
            "RecordStart",
            "RecordStop",
            "RecordStatus",
            "RecordPause",
            "RecordResume",
            "RecordDiscard",
        ],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["Command::new(\"crowbar-recorder\")"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Disposable system copies",
        actions: &[
            "SystemCopyCreate",
            "SystemCopyList",
            "SystemCopyRun",
            "SystemCopyChanges",
            "SystemCopyDiscard",
            "SystemCopyApply",
            "SystemCopyUndo",
            "SystemCopyApplied",
        ],
        required_calls: &[],
        forbidden_writes: &[(
            Scan::EveryDesktopSurface,
            &["crowbaros/system-copies", "\"system-copies\"", "bwrap"],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Time zone and clock",
        actions: &["TimeZoneGet", "TimeZoneList", "TimeZoneSet", "ClockStatus"],
        required_calls: &[(
            "apps/studio-settings/src/date_time.rs",
            &[
                "crowbar_actions::time_zone::TimeZonePaths::system",
                "crowbar_actions::time_zone::clock_status",
                "crowbar_actions::time_zone::set",
            ],
        )],
        forbidden_writes: &[(
            Scan::EveryDesktopSurface,
            &["/etc/localtime", "/usr/share/zoneinfo", "chronyc"],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Time zone suggestions",
        actions: &["ZoneSuggestionsGet", "ZoneSuggestionsSet"],
        required_calls: &[(
            "apps/studio-settings/src/date_time.rs",
            &[
                "crowbar_actions::zone_suggestions::get",
                "crowbar_actions::zone_suggestions::set",
            ],
        )],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["zone-suggestions.json", "ipapi.co"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Clone a Git repository",
        actions: &["GitClone"],
        required_calls: &[
            (
                "apps/shell/src/drawer/effects.rs",
                &[
                    "crate::launcher_client::git::clone_project",
                    "crate::launcher_client::git::plan_clone",
                ],
            ),
            (
                "base/launcher/src/main.rs",
                &[
                    "crowbar_actions::git::clone_repository",
                    "crowbar_actions::git::check_clone_destination",
                ],
            ),
        ],
        forbidden_writes: &[
            (
                Scan::Only(&["apps/shell/src"]),
                &["clone_repository", "check_clone_destination"],
            ),
            (
                Scan::EveryDesktopSurface,
                &["Command::new(\"git\")", "/usr/bin/git", "git clone "],
            ),
        ],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Appearance",
        actions: &[
            "AppearanceGet",
            "AppearanceSet",
            "AppearanceSync",
            "AppearanceHistory",
            "AppearancePin",
            "AppearanceRemove",
            "AppearanceRestore",
            "ProfileList",
            "ProfileSave",
            "ProfileCompare",
            "ProfileApply",
            "ThemeUndo",
            "ThemeList",
            "ThemeApply",
            "WallpaperSet",
        ],
        required_calls: &[
            (
                "apps/studio-settings/src/pages/appearance.rs",
                &[
                    "crowbar_actions::appearance::load_for_edit",
                    "crowbar_actions::appearance::save_checked",
                    "crowbar_actions::appearance::theme_catalog",
                    "crowbar_actions::appearance::save_catalog_checked",
                ],
            ),
            (
                "apps/studio-settings/src/pages/appearance/profiles.rs",
                &[
                    "crowbar_actions::appearance::profiles::list",
                    "crowbar_actions::appearance::profiles::save",
                    "crowbar_actions::appearance::profiles::compare",
                    "crowbar_actions::appearance::profiles::apply",
                ],
            ),
            (
                "apps/studio-settings/src/pages/appearance/history/records.rs",
                &[
                    "crowbar_actions::appearance::history",
                    "crowbar_actions::appearance::history_scene",
                    "crowbar_actions::appearance::pin",
                    "crowbar_actions::appearance::remove_history",
                    "crowbar_actions::appearance::restore",
                    "crowbar_actions::appearance::undo",
                ],
            ),
            (
                "apps/studio-settings/src/main.rs",
                &["crowbar_actions::watch::AppearanceWatcher::spawn_with_catalog"],
            ),
        ],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &[
                    "active_path(",
                    "ThemeStore::active_path",
                    "appearance_directory(",
                    "ThemeStore::appearance_directory",
                    "lock_appearance(",
                    "ThemeStore::lock_appearance",
                    "stage_personalization(",
                    "AppearanceLock::stage_personalization",
                    "ACTIVE_FILE_NAME",
                    "APPEARANCE_DIRECTORY",
                    "APPEARANCE_LOCK",
                    "active.json",
                    "appearance.lock",
                    "appearance-profiles.json",
                    "save_profile(",
                    "apply_profile(",
                    "ThemeStore::appearance_profiles",
                ],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "theme.ini",
                    "colors.css",
                    "apply_theme(",
                    "sync_theme_store",
                    "ThemeStore::for_user",
                    "ThemeStore::new",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/settings.rs"],
        only_options: &[],
    },
    ParityRule {
        surface: "Spelling",
        actions: &["SpellingGet", "SpellingSet", "SpellingAdd", "SpellingRemove"],
        required_calls: &[
            (
                "apps/studio-settings/src/pages/input/spelling.rs",
                &[
                    "crowbar_actions::spelling::get",
                    "crowbar_actions::spelling::set",
                    "crowbar_actions::watch::SpellingWatcher::spawn_with",
                ],
            ),
            (
                "apps/editor/src/spelling.rs",
                &[
                    "crowbar_actions::watch::SpellingWatcher::spawn_with",
                    "crowbar_actions::spelling::add",
                    "crowbar_actions::spelling::remove",
                ],
            ),
            (
                "base/launcher/src/spelling.rs",
                &[
                    "crowbar_actions::watch::SpellingWatcher::spawn_with",
                    "crowbar_actions::spelling::add",
                    "crowbar_actions::spelling::remove",
                ],
            ),
        ],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["spelling.json", "spelling.lock"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Time format",
        actions: &["TimeFormatGet", "TimeFormatSet"],
        required_calls: &[
            (
                "base/launcher/src/time_format.rs",
                &["crowbar_actions::watch::TimeFormatWatcher::spawn_with"],
            ),
            (
                "apps/files/src/main.rs",
                &["crowbar_actions::watch::TimeFormatWatcher::for_user"],
            ),
            (
                "apps/studio-settings/src/main.rs",
                &["crowbar_actions::watch::TimeFormatWatcher::for_user"],
            ),
            (
                "apps/studio-settings/src/date_time.rs",
                &["crowbar_actions::time_format::set"],
            ),
            (
                "apps/transfer/src/main.rs",
                &["crowbar_actions::watch::TimeFormatWatcher::for_user"],
            ),
            (
                "apps/viewer/src/main.rs",
                &["crowbar_actions::watch::TimeFormatWatcher::for_user"],
            ),
        ],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["time-format.json", "time-format.lock"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Windows",
        actions: &[
            "WindowsPlacementGet",
            "WindowsPlacementSet",
            "WindowsPlacementCapture",
            "WindowsPlacementReset",
        ],
        required_calls: &[
            (
                "apps/studio-settings/src/pages/windows.rs",
                &[
                    "crowbar_actions::windows::placement::get_with",
                    "crowbar_actions::windows::placement::set_with",
                    "crowbar_actions::windows::placement::capture_with",
                    "crowbar_actions::windows::placement::save_captured_with",
                    "crowbar_actions::windows::placement::reset_with",
                ],
            ),
            (
                "base/launcher/src/main.rs",
                &["crowbar_actions::windows::placement::capture"],
            ),
        ],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &["windows.json", "windows.lock", "windows_path("],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "configure_window_default",
                    "configure_window_app",
                    "clear_window_placement",
                ],
            ),
        ],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Input",
        actions: &["InputGet", "InputSet"],
        required_calls: &[
            (
                "apps/studio-settings/src/pages/input.rs",
                &["crowbar_actions::input::get_with", "crowbar_actions::input::set_with"],
            ),
            (
                "apps/studio-settings/src/main.rs",
                &["crowbar_actions::watch::InputWatcher::spawn_with"],
            ),
        ],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &[
                    "input.json",
                    "input.lock",
                    "input_path(",
                    "InputPaths::input_path",
                    "lock_path(",
                    "InputPaths::lock_path",
                ],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "\"input_config\"",
                    "\"configure_input\"",
                    "load_input_config",
                    "configure_input",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/input_config.rs"],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Sound",
        actions: &["SoundGet", "SoundSet"],
        required_calls: &[(
            "apps/studio-settings/src/sound.rs",
            &[
                "crowbar_actions::sound::get",
                "crowbar_actions::sound::set",
                "crowbar_actions::pw_mon::watch_args",
                "crowbar_actions::pw_mon::names_a_change",
            ],
        )],
        forbidden_writes: &[(
            Scan::Only(&["apps/studio-settings/src"]),
            &["wpctl", "set-volume", "get-volume", "set-mute", "set-default"],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Bluetooth",
        actions: &[
            "BluetoothGet",
            "BluetoothSet",
            "BluetoothScan",
            "BluetoothPair",
            "BluetoothConnect",
            "BluetoothDisconnect",
            "BluetoothRemove",
        ],
        required_calls: &[(
            "apps/studio-settings/src/bluetooth.rs",
            &[
                "crowbar_actions::bluetooth::get",
                "crowbar_actions::bluetooth::set",
                "crowbar_actions::bluetooth::Discovery::start",
                "crowbar_actions::bluetooth::pair",
                "crowbar_actions::bluetooth::connect",
                "crowbar_actions::bluetooth::disconnect",
                "crowbar_actions::bluetooth::remove",
                "crowbar_actions::dbus_props::watch::ObjectWatcher::spawn",
            ],
        )],
        forbidden_writes: &[
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "org.bluez",
                    "ADAPTER_INTERFACE",
                    "ADAPTER_POWERED",
                    "ADAPTER_START_DISCOVERY",
                    "ADAPTER_STOP_DISCOVERY",
                    "ADAPTER_REMOVE_DEVICE",
                    "DEVICE_PAIR",
                    "DEVICE_CONNECT",
                    "DEVICE_DISCONNECT",
                    "NoInputNoOutput",
                ],
            ),
            (
                Scan::Only(&[
                    "apps/studio-settings/src/bluetooth.rs",
                    "apps/studio-settings/src/pages/bluetooth.rs",
                    "apps/studio-settings/src/pages/bluetooth",
                ]),
                &["zbus", "fetch_managed_objects"],
            ),
        ],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Network",
        actions: &[
            "NetworkGet",
            "NetworkSet",
            "NetworkScan",
            "NetworkConnect",
            "NetworkDisconnect",
            "NetworkForget",
        ],
        required_calls: &[(
            "apps/studio-settings/src/network.rs",
            &[
                "crowbar_actions::network::get",
                "crowbar_actions::network::scan",
                "crowbar_actions::network::connect",
                "crowbar_actions::network::disconnect",
                "crowbar_actions::network::forget",
                "crowbar_actions::dbus_props::watch::ObjectWatcher::spawn",
            ],
        )],
        forbidden_writes: &[
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "net.connman.iwd",
                    "STATION_INTERFACE",
                    "KNOWN_NETWORK_INTERFACE",
                    "GetOrderedNetworks",
                    "\"ip\"",
                ],
            ),
            (
                Scan::Only(&[
                    "apps/studio-settings/src/network.rs",
                    "apps/studio-settings/src/pages/network.rs",
                    "apps/studio-settings/src/pages/network",
                ]),
                &["zbus", "fetch_managed_objects", "Command::new"],
            ),
        ],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Displays",
        actions: &["DisplaysList", "DisplaysConfigure", "DisplaysKeep", "DisplaysRevert"],
        required_calls: &[(
            "apps/studio-settings/src/fulcrum.rs",
            &[
                "crowbar_actions::displays::fetch_outputs",
                "crowbar_actions::displays::apply_outputs",
                "crowbar_actions::displays::trial_output",
                "crowbar_actions::displays::decide_output",
            ],
        )],
        forbidden_writes: &[(
            Scan::Only(&["apps/studio-settings/src"]),
            &[
                "\"outputs\"",
                "\"configure_output\"",
                "\"trial_output\"",
                "\"confirm_output\"",
                "\"revert_output\"",
                "ConfigureOutput",
                "TrialOutput",
                "ConfirmOutput",
                "RevertOutput",
                "exchange_displays",
            ],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Power",
        actions: &["PowerGet", "PowerSet", "IdleArtGet", "IdleArtSet", "IdleArtDisable"],
        required_calls: &[
            (
                "apps/studio-settings/src/pages/power.rs",
                &["crowbar_actions::power::get_with", "crowbar_actions::power::set_with"],
            ),
            (
                "apps/studio-settings/src/main.rs",
                &[
                    "crowbar_actions::watch::PowerWatcher::spawn_with",
                    "crowbar_actions::watch::IdleArtWatcher::spawn_with",
                ],
            ),
            (
                "apps/studio-settings/src/pages/power.rs",
                &[
                    "crowbar_actions::idle_art::get",
                    "crowbar_actions::idle_art::save_if_unchanged",
                ],
            ),
        ],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &[
                    "power.json",
                    "power.lock",
                    "power_path(",
                    "PowerPaths::power_path",
                    "lock_path(",
                    "PowerPaths::lock_path",
                ],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "idle.json",
                    "idle.lock",
                    "IdleArtPaths::idle_path",
                    "IdleArtPaths::lock_path",
                ],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "\"power_config\"",
                    "\"configure_power\"",
                    "load_power_config",
                    "configure_power",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/power_config.rs"],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Default Apps",
        actions: &["DefaultAppsGet", "DefaultAppsSet"],
        required_calls: &[(
            "apps/studio-settings/src/pages/default_apps.rs",
            &[
                "crowbar_actions::default_apps::get",
                "crowbar_actions::default_apps::set",
                "crowbar_actions::watch::DefaultAppsWatcher::spawn_with",
            ],
        )],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &[
                    "\"mimeapps.list\"",
                    "\".config/mimeapps.list\"",
                    "personal_mimeapps(",
                    "FolderApps::personal_mimeapps",
                    "[Default Applications]",
                ],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "mimeapps.list",
                    "PERSONAL_MIMEAPPS",
                    "SYSTEM_MIMEAPPS",
                    "default_apps_for(",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/default_apps.rs"],
        only_options: &[],
    },
    ParityRule {
        surface: "The shell's launcher",
        actions: &["AppsList", "AppsStart"],
        required_calls: &[
            (
                "apps/shell/src/catalog.rs",
                &[
                    "crowbar_actions::apps::discover_personal_and_system",
                    "crowbar_actions::apps::merge_entries",
                ],
            ),
            (
                "apps/shell/src/launcher_client.rs",
                &["crowbar_actions::apps::launch_desktop_at"],
            ),
        ],
        forbidden_writes: &[(
            Scan::Only(&["apps/shell/src"]),
            &["[Desktop Entry]", "TryExec", "\"op\": \"launch\"", "\"op\":\"launch\""],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Opening folders from Files and the Agent's surface",
        actions: &["AppsOpenFolder"],
        required_calls: &[
            ("apps/files/src/launcher.rs", &["crowbar_actions::apps::open_folder"]),
            (
                "apps/shell/src/launcher_client.rs",
                &["crowbar_actions::apps::open_folder_at"],
            ),
        ],
        forbidden_writes: &[(
            Scan::Only(&["apps/files/src", "apps/shell/src"]),
            &["Command::new(\"foot\")", "xdg-terminal-exec"],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Create a theme from Files",
        actions: &["AppsStart"],
        required_calls: &[("apps/files/src/launcher.rs", &["crowbar_actions::apps::start"])],
        forbidden_writes: &[(Scan::Only(&["apps/files/src"]), &["crowbaros-theme-studio"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Open With in Files",
        actions: &["AppsStart"],
        required_calls: &[(
            "apps/files/src/launcher.rs",
            &[
                "crowbar_actions::open_with::apps_for",
                "crowbar_actions::open_with::open",
            ],
        )],
        forbidden_writes: &[(
            Scan::Only(&["apps/files/src"]),
            &["mimeapps.list", "mimeinfo.cache", "\"applications\""],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Launcher entries",
        actions: &[],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["[Desktop Entry]"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "The desktop is Fulcrum on Void",
        actions: &[],
        required_calls: &[],
        forbidden_writes: &[(
            Scan::EveryDesktopSurface,
            &["hyprctl", "HYPRLAND_INSTANCE_SIGNATURE", "systemctl", "systemd-run"],
        )],
        forbidden_files: &[
            "apps/shell/src/compositor/hyprland.rs",
            "apps/studio-settings/src/session.rs",
        ],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Storage (Snapshots list)",
        actions: &["SnapshotsList"],
        required_calls: &[(
            "apps/studio-settings/src/storage.rs",
            &["crowbar_actions::snapshots::list"],
        )],
        forbidden_writes: &[(Scan::Only(&["apps/studio-settings/src/storage.rs"]), &["\"-n\""])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Studio Settings — Storage (Snapshots create, restore)",
        actions: &["SnapshotsCreate", "SnapshotsRestore"],
        required_calls: &[(
            "apps/studio-settings/src/storage.rs",
            &[
                "crowbar_actions::snapshots::create",
                "crowbar_actions::snapshots::restore",
            ],
        )],
        forbidden_writes: &[(
            Scan::Only(&["apps/studio-settings/src"]),
            &["/usr/bin/sudo", "/usr/bin/foot", "\"sudo\"", "crowbar-snapshots"],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Quick Settings — power (restart, power off, sleep)",
        actions: &["PowerRestart", "PowerOff", "PowerSleep"],
        // Quick Settings delegates via Base's launcher so the shell stays off the root helper socket.
        required_calls: &[(
            "base/launcher/src/quick_controls.rs",
            &["crowbar_actions::power::run_act"],
        )],
        forbidden_writes: &[(
            Scan::Only(&["apps/shell/src", "base/launcher/src"]),
            &[
                "/usr/bin/sudo",
                "\"sudo\"",
                "/usr/bin/reboot",
                "/usr/bin/poweroff",
                "/usr/bin/zzz",
            ],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Software — Packages",
        actions: &[
            "SoftwareSearch",
            "SoftwareShow",
            "SoftwareInstall",
            "SoftwareRemove",
            "SoftwareUpdate",
        ],
        required_calls: &[
            (
                "apps/software/src/transactions.rs",
                &[
                    "crowbar_actions::software::search",
                    "crowbar_actions::software::show",
                    "crowbar_actions::software::install_at",
                    "crowbar_actions::software::remove_at",
                    "crowbar_actions::software::update_at",
                ],
            ),
            (
                "apps/software/src/lib.rs",
                &[
                    "crowbar_actions::software::InventoryQuery::Installed",
                    "crowbar_actions::software::InventoryQuery::InstalledByHand",
                ],
            ),
        ],
        forbidden_writes: &[
            (
                Scan::Only(&["apps/software/src"]),
                &[
                    "/usr/bin/sudo",
                    "/usr/bin/foot",
                    "\"sudo\"",
                    "--transaction",
                    "\"-Rs\"",
                    "\"-MRs\"",
                    "\"-MR\"",
                    "\"installed_size: \"",
                ],
            ),
            (
                Scan::Only(&["apps/software/src"]),
                &[
                    "xbps-query",
                    "XBPS_QUERY_NAME",
                    "DEFAULT_XBPS_QUERY",
                    "xbps_query_path",
                    "InventoryQuery",
                ],
            ),
            (Scan::Only(&["apps/software/src/lib.rs"]), &["Command::new("]),
        ],
        forbidden_files: &[],
        only_options: &[("apps/software/src/lib.rs", &[])],
    },
    ParityRule {
        surface: "Software — Vendor apps",
        actions: &[
            "VendorAppsList",
            "VendorAppsShow",
            "VendorAppsSave",
            "VendorAppsInstall",
            "VendorAppsRemove",
            "VendorAppsUpdate",
            "VendorAppsCheck",
        ],
        required_calls: &[(
            "apps/software/src/transactions.rs",
            &[
                "crowbar_vendor_apps::list",
                "crowbar_vendor_apps::show",
                "crowbar_vendor_apps::install_at",
                "crowbar_vendor_apps::update_at",
                "crowbar_vendor_apps::remove_at",
                "crowbar_vendor_apps::check",
            ],
        )],
        forbidden_writes: &[(
            Scan::EveryDesktopSurface,
            &[".crowbar-install.json", "/usr/share/crowbaros/recipes"],
        )],
        forbidden_files: &["libs/crowbar-vendor-apps/src/bin/crowbar_install.rs"],
        only_options: &[],
    },
    ParityRule {
        surface: "Monitor — Services & Storage",
        actions: &[
            "ServicesList",
            "ServicesShow",
            "ServicesStart",
            "ServicesStop",
            "ServicesRestart",
        ],
        required_calls: &[(
            "apps/monitor/src/services.rs",
            &[
                "crowbar_actions::services::list",
                "crowbar_actions::services::run_act_at",
            ],
        )],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &[
                    "/run/crowbar-monitor/services",
                    "/var/service",
                    "/usr/bin/sv",
                    "supervise/",
                ],
            ),
            (
                Scan::Only(&["apps/monitor/src"]),
                &["\"sv\"", "/usr/bin/sudo", "\"sudo\"", "/usr/bin/foot"],
            ),
        ],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Diagnostics — a core copied to the person",
        actions: &["DiagnosticsCore"],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["/var/log/crowbar-cores"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Theme bundle validation",
        actions: &["ThemeValidate", "ThemeInstall", "ThemeDownload", "ThemeUpdate"],
        required_calls: &[(
            "apps/theme-studio/src/ui/work.rs",
            &[
                "crowbar_actions::appearance::install::review_local",
                "crowbar_actions::appearance::install::install_reviewed",
                "crowbar_actions::appearance::install::update",
                "crowbar_actions::appearance::apply_listed_theme",
            ],
        )],
        forbidden_writes: &[(
            Scan::EveryDesktopSurface,
            &["crowbar_theme::validation", "\"theme.json\""],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Personal wallpaper",
        actions: &["WallpaperPin", "WallpaperFollow"],
        required_calls: &[
            (
                "base/launcher/src/person_state.rs",
                &["crowbar_actions::appearance::follow_theme_wallpaper"],
            ),
            (
                "apps/studio-settings/src/pages/appearance/wallpaper.rs",
                &[
                    "crowbar_actions::appearance::load_wallpaper_for_edit",
                    "crowbar_actions::appearance::PersonalPicture::read",
                    "crowbar_actions::appearance::PhotoEdit::follow",
                ],
            ),
            (
                "apps/files/src/controller/wallpaper.rs",
                &[
                    "crowbar_actions::appearance::load_wallpaper_for_edit",
                    "crowbar_actions::appearance::set_personal_wallpaper",
                    "crowbar_actions::appearance::follow_theme_wallpaper",
                ],
            ),
            (
                "apps/viewer/src/wallpaper.rs",
                &[
                    "crowbar_actions::appearance::load_wallpaper_for_edit",
                    "crowbar_actions::appearance::set_personal_wallpaper",
                    "crowbar_actions::appearance::follow_theme_wallpaper",
                ],
            ),
        ],
        forbidden_writes: &[],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Theme Studio catalog",
        actions: &["ThemeList", "ThemeApply"],
        required_calls: &[
            (
                "apps/theme-studio/src/lib.rs",
                &[
                    "crowbar_actions::appearance::apply_theme",
                    "crowbar_actions::appearance::cycle_background",
                    "crowbar_actions::appearance::save_custom_theme",
                ],
            ),
            (
                "apps/theme-studio/src/ui/work.rs",
                &[
                    "crowbar_actions::appearance::review_theme_removal",
                    "crowbar_actions::appearance::delete_reviewed_theme",
                ],
            ),
        ],
        forbidden_writes: &[(
            Scan::Only(&["apps/theme-studio/src"]),
            &[
                ".save_custom_theme(",
                ".delete_custom_theme(",
                ".apply_theme(",
                ".apply_with_wallpaper(",
            ],
        )],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Theme Studio drafts",
        actions: &[
            "ThemeDrafts",
            "ThemeCreate",
            "ThemeEdit",
            "ThemeSave",
            "ThemeExport",
            "ThemeSuggest",
            "ThemeArtwork",
            "ThemePreview",
            "ThemeCancel",
        ],
        required_calls: &[
            (
                "apps/theme-studio/src/ui/generation.rs",
                &["crowbar_actions::appearance::drafts::generate_artwork"],
            ),
            (
                "apps/theme-studio/src/ui/export/mod.rs",
                &["crowbar_actions::appearance::export::export_saved"],
            ),
            (
                "apps/theme-studio/src/ui/wallpapers/render.rs",
                &["crowbar_actions::appearance::drafts::WallpaperStudy::render"],
            ),
            (
                "apps/theme-studio/src/ui/compare/trial.rs",
                &["crowbar_actions::appearance::connect_draft_trial"],
            ),
            (
                "apps/theme-studio/src/ui.rs",
                &["crowbar_actions::appearance::drafts::summaries"],
            ),
            (
                "apps/theme-studio/src/ui/work.rs",
                &[
                    "crowbar_actions::appearance::drafts::open_draft",
                    "crowbar_actions::appearance::drafts::import_palette",
                    "crowbar_actions::appearance::drafts::suggest",
                    "crowbar_actions::appearance::drafts::cancel_suggestions",
                    "crowbar_actions::appearance::drafts::artwork_offer",
                    "crowbar_actions::appearance::drafts::keep_artwork",
                    "crowbar_actions::appearance::drafts::discard_artwork",
                    "crowbar_actions::appearance::apply_saved_draft",
                    "crowbar_actions::appearance::drafts::save_draft",
                    "crowbar_actions::appearance::drafts::save_as_theme",
                ],
            ),
        ],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["theme-drafts", "draft.json"])],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "The shell's theme switcher",
        actions: &["WallpaperSet", "WallpaperNext"],
        required_calls: &[(
            "base/launcher/src/person_state.rs",
            &[
                "crowbar_actions::appearance::apply_theme_result",
                "crowbar_actions::appearance::cycle_background_result",
                "crowbar_actions::appearance::set_background_for",
            ],
        )],
        forbidden_writes: &[],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Live switcher choices",
        actions: &[
            "ThemeFavorite",
            "ThemeList",
            "ThemePreview",
            "ThemeApply",
            "ThemeCancel",
        ],
        required_calls: &[
            (
                "base/launcher/src/person_state/browse.rs",
                &[
                    "crowbar_actions::appearance::favorite_theme",
                    "crowbar_actions::appearance::preview_background",
                ],
            ),
            (
                "base/launcher/src/trials/service.rs",
                &["crowbar_actions::appearance::ThemeTrial::stage_background"],
            ),
            (
                "apps/shell/src/launcher_client/switcher.rs",
                &["crowbar_actions::appearance::ConnectedTrial::browse_on"],
            ),
            (
                "apps/studio-settings/src/pages/appearance/catalog.rs",
                &["crowbar_actions::appearance::accept_trial"],
            ),
        ],
        forbidden_writes: &[],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Desktop appearance recovery",
        actions: &["AppearanceReset"],
        required_calls: &[("base/launcher/src/main.rs", &["crowbar_actions::appearance::reset"])],
        forbidden_writes: &[],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Desktop appearance trials",
        actions: &["ThemePreview", "ThemeCancel", "ThemeApply"],
        required_calls: &[(
            "base/launcher/src/trials/service.rs",
            &[
                "crowbar_actions::appearance::ThemeTrial::stage",
                "crowbar_actions::appearance::ThemeTrial::stage_draft",
                "crowbar_actions::appearance::ThemeTrial::apply_fresh",
            ],
        )],
        forbidden_writes: &[],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Windows and workspaces",
        actions: &[
            "WindowsList",
            "WorkspacesShow",
            "WindowsMove",
            "WindowsFocus",
            "WindowsClose",
            "WindowsMinimize",
            "WindowsUnminimize",
        ],
        // The shell keeps its own control channel (`required_calls: &[]`), only banning direct protocol clients.
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, WINDOWS_PROTOCOL_TOKENS)],
        forbidden_files: &[],
        only_options: &[],
    },
];

/// What only `crowbar_actions::windows` may say: the `crowbar_windows_v1`
/// interfaces and the person's actions socket.
const WINDOWS_PROTOCOL_TOKENS: &[&str] = &[
    "crowbar_windows_",
    "crowbar-windows-v1",
    "/run/crowbar-apps/actions",
    "CROWBAR_ACTIONS_SOCKET",
];

/// One file as the rules read it.
struct ReadFile {
    path: String,
    /// Whether the whole file is test code: the `mod` that declares it is
    /// under `#[cfg(test)]`, or it is inside such a module.
    test_only: bool,
    /// Its tokens outside the items under `#[cfg(test)]`.
    code: Vec<Token>,
    /// Every string literal of `code` as the source has it, each between
    /// its quotes and on a line of its own.
    strings: String,
    /// `code` as [`spelled`] spells it.
    spelling: String,
}

/// The repository as the rules read it.
struct Repo {
    /// [`desktop_surfaces`].
    surfaces: Vec<String>,
    files: Vec<ReadFile>,
    /// The files of a rule's `forbidden_files` that are there.
    present: BTreeSet<String>,
}

impl Repo {
    /// `files` are Rust sources, each with its path from the repository,
    /// and `present` the other files known to be there.
    fn new(surfaces: Vec<String>, files: &[(String, String)], present: BTreeSet<String>) -> Self {
        let files = read_code(files)
            .into_iter()
            .map(|file| {
                let strings = file
                    .code
                    .iter()
                    .filter_map(|token| match token {
                        Token::Text(text) => Some(format!("\"{text}\"\n")),
                        _ => None,
                    })
                    .collect();
                ReadFile {
                    path: file.path.clone(),
                    test_only: file.test_only,
                    spelling: spelled(&file.code),
                    code: file.code,
                    strings,
                }
            })
            .collect();
        Self {
            surfaces,
            files,
            present,
        }
    }

    fn file(&self, path: &str) -> Option<&ReadFile> {
        self.files.iter().find(|file| file.path == path)
    }

    fn exists(&self, path: &str) -> bool {
        self.present.contains(path) || self.file(path).is_some()
    }

    /// Every file at or under `path` that holds production code: every one
    /// but those that are test code alone.
    fn production_files<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a ReadFile> {
        self.files.iter().filter(move |file| {
            !file.test_only
                && file
                    .path
                    .strip_prefix(path)
                    .is_some_and(|inside| inside.is_empty() || inside.starts_with('/'))
        })
    }
}

/// `tokens` with nothing between them, each string literal between quotes.
/// Where [`written_in`] finds some code among tokens, the spelling of the
/// tokens holds the spelling of the code.
fn spelled(tokens: &[Token]) -> String {
    let mut spelling = String::new();
    for token in tokens {
        match token {
            Token::Ident(word) => spelling.push_str(word),
            Token::PathSep => spelling.push_str("::"),
            Token::Punct(c) => spelling.push(*c),
            Token::Text(text) => {
                spelling.push('"');
                spelling.push_str(text);
                spelling.push('"');
            }
        }
    }
    spelling
}

/// Whether `code` is written in the production code of `file`, whatever
/// space stands between its parts. A name at either end of `code` may be
/// the end or the start of a longer one.
fn written_in(file: &ReadFile, code: &[Token]) -> bool {
    let Some(last) = code.len().checked_sub(1) else {
        return false;
    };
    if !file.spelling.contains(&spelled(code)) {
        return false;
    }
    file.code.windows(code.len()).any(|window| {
        window
            .iter()
            .zip(code)
            .enumerate()
            .all(|(at, (found, wanted))| match (found, wanted) {
                (Token::Ident(found), Token::Ident(wanted)) => match (at == 0, at == last) {
                    (true, true) => found.contains(wanted.as_str()),
                    (true, false) => found.ends_with(wanted.as_str()),
                    (false, true) => found.starts_with(wanted.as_str()),
                    (false, false) => found == wanted,
                },
                _ => found == wanted,
            })
    })
}

/// Whether the production code of `file` spells the forbidden `token`,
/// whose tokens are `code`: in a string literal, or as code.
fn spells_token(file: &ReadFile, token: &str, code: &[Token]) -> bool {
    file.strings.contains(token) || written_in(file, code)
}

/// The names of the path `tokens` are, where they are a path and nothing
/// else.
fn path_names(tokens: &[Token]) -> Option<Vec<&str>> {
    let mut names = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Ident(name) if index % 2 == 0 => names.push(name.as_str()),
            Token::PathSep if index % 2 == 1 => {}
            _ => return None,
        }
    }
    (tokens.len() % 2 == 1).then_some(names)
}

/// The `use` items among `code`: where each starts and ends, and every name
/// they bring into scope with the full path it stands for.
type UseItems = (Vec<(usize, usize)>, Vec<(Vec<String>, String)>);

fn use_items(code: &[Token]) -> UseItems {
    let mut items = Vec::new();
    let mut imports = Vec::new();
    let mut at = 0;
    while at < code.len() {
        if !spells(&code[at..], &["use"]) {
            at += 1;
            continue;
        }
        let end = code[at..]
            .iter()
            .position(|token| *token == Token::Punct(';'))
            .map_or(code.len(), |offset| at + offset);
        use_tree_imports(&code[at + 1..end], &[], &mut imports);
        items.push((at, end));
        at = end + 1;
    }
    (items, imports)
}

/// Whether the production code of `file` makes `call`, the full path of a
/// function. The path is written in full, or from a name a `use` item of
/// the file brings into scope: the function, its module, or another name
/// for either. It is a call where its arguments follow it, with or without
/// the types it is called with, or where it is handed alone as an argument
/// of a call, which is how a function is given to the one that calls it and
/// a value to the one that asks with it. A path inside a `use` item, a
/// string, a comment, or test code is no call.
fn makes_call(file: &ReadFile, call: &str) -> bool {
    let wanted = code_tokens(call);
    let Some(wanted) = path_names(&wanted) else {
        return false;
    };
    let code = &file.code;
    let (items, imports) = use_items(code);
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while let Some(token) = code.get(at) {
        match token {
            Token::Punct('(' | '[' | '{') => open.push(at),
            Token::Punct(')' | ']' | '}') => {
                open.pop();
            }
            Token::Ident(first)
                if starts_a_path(code, at) && !items.iter().any(|&(from, to)| from <= at && at < to) =>
            {
                let mut written = vec![first.as_str()];
                let mut end = at + 1;
                while let [Token::PathSep, Token::Ident(next), ..] = &code[end..] {
                    written.push(next);
                    end += 2;
                }
                let stands_for = imports.iter().find(|(_, name)| name == first);
                let meant: Vec<&str> = match stands_for {
                    Some((full, _)) => full
                        .iter()
                        .map(String::as_str)
                        .chain(written[1..].iter().copied())
                        .collect(),
                    None => written,
                };
                let called = matches!(
                    &code[end..],
                    [Token::Punct('('), ..] | [Token::PathSep, Token::Punct('<'), ..]
                );
                if meant == wanted && (called || is_handed_on(code, open.last().copied(), at, end)) {
                    return true;
                }
                at = end;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    false
}

/// Whether the name at `at` starts a path: no `::` joins it to a name or to
/// a list of types before it.
fn starts_a_path(code: &[Token], at: usize) -> bool {
    match at.checked_sub(1).map(|before| &code[before]) {
        Some(Token::PathSep) => !matches!(
            at.checked_sub(2).map(|before| &code[before]),
            Some(Token::Ident(_) | Token::Punct('>'))
        ),
        _ => true,
    }
}

/// Whether the path written from `start` to `end` is handed alone as an
/// argument of a call: it is all there is between two of the commas, or the
/// parentheses, of arguments that follow a function's name. The arguments
/// of a macro are not a call's.
fn is_handed_on(code: &[Token], opened: Option<usize>, start: usize, end: usize) -> bool {
    let Some(opened) = opened else {
        return false;
    };
    let of_a_call = code[opened] == Token::Punct('(')
        && matches!(
            opened.checked_sub(1).map(|before| &code[before]),
            Some(Token::Ident(_) | Token::Punct('>'))
        );
    of_a_call
        && (start == opened + 1 || code[start - 1] == Token::Punct(','))
        && matches!(code.get(end), Some(Token::Punct(')' | ',')))
}

/// What `rule` finds wrong in `repo`: the violations no exception can
/// excuse, and each forbidden token it finds.
fn rule_findings(repo: &Repo, rule: &ParityRule) -> (Vec<String>, Vec<Bypass>) {
    let mut violations = Vec::new();
    let mut bypasses = Vec::new();

    for rel in rule.forbidden_files {
        if repo.exists(rel) {
            violations.push(format!(
                "[{}] legacy file still exists and must stay removed: {rel}",
                rule.surface
            ));
        }
    }

    for (rel, calls) in rule.required_calls {
        let Some(file) = repo.file(rel) else {
            violations.push(format!("[{}] required source file missing: {rel}", rule.surface));
            continue;
        };
        for call in *calls {
            if !makes_call(file, call) {
                violations.push(format!(
                    "[{}] {rel} must delegate through crowbar-actions (missing '{call}')",
                    rule.surface
                ));
            }
        }
    }

    for (scan, forbidden_tokens) in rule.forbidden_writes {
        let scan_paths: Vec<&str> = match scan {
            Scan::EveryDesktopSurface => repo.surfaces.iter().map(String::as_str).collect(),
            Scan::Only(paths) => paths.to_vec(),
        };
        let files: Vec<&ReadFile> = scan_paths.iter().flat_map(|path| repo.production_files(path)).collect();
        if files.is_empty() {
            violations.push(format!(
                "[{}] no Rust source files found under {:?}",
                rule.surface, scan_paths
            ));
            continue;
        }
        let forbidden: Vec<(&'static str, Vec<Token>)> = forbidden_tokens
            .iter()
            .map(|token| (*token, code_tokens(token)))
            .collect();
        for file in files {
            for (token, code) in &forbidden {
                if spells_token(file, token, code) {
                    bypasses.push(Bypass {
                        rule: rule.surface,
                        file: file.path.clone(),
                        token,
                    });
                }
            }
        }
    }

    for (rel, allowed) in rule.only_options {
        let Some(file) = repo.file(rel) else {
            continue;
        };
        for token in &file.code {
            if let Token::Text(option) = token
                && option.len() > 1
                && option.starts_with('-')
                && !allowed.contains(&option.as_str())
            {
                violations.push(format!(
                    "[{}] {rel}: spells the command-line option '{option}', and may spell only {allowed:?}",
                    rule.surface
                ));
            }
        }
    }

    (violations, bypasses)
}

/// The bypasses of `bypasses` that no exception of `exceptions` excuses,
/// each as the violation it is.
fn unexcused(bypasses: &[Bypass], exceptions: &[Exception]) -> Vec<String> {
    bypasses
        .iter()
        .filter(|bypass| !exceptions.iter().any(|exception| exception.excuses(bypass)))
        .map(ToString::to_string)
        .collect()
}

/// The errors for each exception of `exceptions` that names no app or does
/// not say what its file does, and for each that excuses none of
/// `bypasses`.
fn stale_exception_errors(bypasses: &[Bypass], exceptions: &[Exception]) -> Vec<String> {
    let mut errors = Vec::new();
    for exception in exceptions {
        if exception.surface.is_empty() || exception.bypasses.is_empty() {
            errors.push(format!(
                "the exception for {} must name its app and say what the file does itself",
                exception.file
            ));
        }
        if !bypasses.iter().any(|bypass| exception.excuses(bypass)) {
            errors.push(format!(
                "{} no longer trips [{}] with '{}' in {} ({}): remove its exception from EXCEPTIONS",
                exception.surface, exception.rule, exception.token, exception.file, exception.bypasses
            ));
        }
    }
    errors
}

/// The variants of the enum `name` that the production code of `files`
/// declares, where exactly one of them declares it.
fn declared_variants(files: &[(String, String)], name: &str) -> Result<Vec<String>, String> {
    let mut declared = Vec::new();
    for file in read_code(files) {
        if file.test_only {
            continue;
        }
        let tokens = &file.code;
        for at in 0..tokens.len() {
            if !spells(&tokens[at..], &["enum", name, "{"]) {
                continue;
            }
            let close = group_end(tokens, at + 2).saturating_sub(1);
            let mut variants = Vec::new();
            let mut next = at + 3;
            while next < close {
                let mut named = next;
                while spells(&tokens[named..], &["#", "["]) {
                    named = group_end(tokens, named + 1);
                }
                if let Some(Token::Ident(variant)) = tokens.get(named).filter(|_| named < close) {
                    variants.push(variant.clone());
                }
                next = item_end(tokens, next).max(next + 1);
            }
            declared.push((file.path.as_str(), variants));
        }
    }
    match declared.as_mut_slice() {
        [(_, variants)] => Ok(std::mem::take(variants)),
        [] => Err(format!("no file declares `enum {name}`")),
        several => Err(format!(
            "`enum {name}` is declared in {}",
            several
                .iter()
                .map(|(path, _)| format!("`{path}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        )),
    }
}

/// The errors for each of `ids`, the variants of `ActionId`, that no rule
/// of `rules` names, and for each action a rule names that is none of them.
fn action_errors(rules: &[ParityRule], ids: &[String]) -> Vec<String> {
    let covered: BTreeSet<&str> = rules.iter().flat_map(|rule| rule.actions.iter().copied()).collect();
    let mut errors: Vec<String> = ids
        .iter()
        .filter(|id| !covered.contains(id.as_str()))
        .map(|id| format!("`{ACTION_IDS}::{id}` has no ParityRule in COVERED_SURFACES (xtask/src/parity.rs)"))
        .collect();
    for rule in rules {
        for action in rule.actions {
            if !ids.iter().any(|id| id == action) {
                errors.push(format!(
                    "[{}] names the action `{action}`, and `{ACTION_IDS}` has no such variant",
                    rule.surface
                ));
            }
        }
    }
    errors
}

/// Everything `rules` find wrong in `repo` that `exceptions` do not excuse,
/// and each exception that excuses nothing.
fn parity_errors(repo: &Repo, rules: &[ParityRule], exceptions: &[Exception]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut found = Vec::new();
    for rule in rules {
        let (violations, bypasses) = rule_findings(repo, rule);
        errors.extend(violations);
        errors.extend(unexcused(&bypasses, exceptions));
        found.extend(bypasses);
    }
    errors.extend(stale_exception_errors(&found, exceptions));
    errors
}

/// The directory of a crate's sources that holds `path`: `path` up to its
/// `src` directory, or all of it where it names none.
fn source_root(path: &str) -> &str {
    if path.ends_with("/src") {
        return path;
    }
    path.find("/src/").map_or(path, |at| &path[..at + "/src".len()])
}

/// Reads what `rules` read of the repository at `repo_root`: the sources of
/// each crate a rule scans or names a file of, with the workspace's apps
/// and Base's launcher.
fn read_repo(repo_root: &Path, rules: &[ParityRule]) -> Result<Repo, String> {
    let surfaces = desktop_surfaces(repo_root, &manifests::read_toml(&repo_root.join("Cargo.toml"))?)?;
    let mut roots: BTreeSet<&str> = surfaces.iter().map(|surface| source_root(surface)).collect();
    let mut present = BTreeSet::new();
    for rule in rules {
        for (scan, _) in rule.forbidden_writes {
            if let Scan::Only(paths) = scan {
                roots.extend(paths.iter().map(|path| source_root(path)));
            }
        }
        roots.extend(rule.required_calls.iter().map(|(file, _)| source_root(file)));
        roots.extend(rule.only_options.iter().map(|(file, _)| source_root(file)));
        present.extend(
            rule.forbidden_files
                .iter()
                .filter(|file| repo_root.join(file).exists())
                .map(|file| (*file).to_owned()),
        );
    }
    let mut files = Vec::new();
    for root in roots {
        files.extend(read_sources(repo_root, &repo_root.join(root))?);
    }
    files.sort();
    files.dedup();
    Ok(Repo::new(surfaces, &files, present))
}

pub(crate) fn check_parity(repo_root: &Path, errors: &mut Vec<String>) {
    let mut found = Vec::new();
    match read_repo(repo_root, COVERED_SURFACES) {
        Ok(repo) => found.extend(parity_errors(&repo, COVERED_SURFACES, EXCEPTIONS)),
        Err(err) => found.push(err),
    }
    match read_sources(repo_root, &repo_root.join(ACTIONS_SOURCE)).and_then(|files| {
        declared_variants(&files, ACTION_IDS).map_err(|err| format!("{err} under `{ACTIONS_SOURCE}`"))
    }) {
        Ok(ids) => found.extend(action_errors(COVERED_SURFACES, &ids)),
        Err(err) => found.push(err),
    }
    errors.extend(found.into_iter().map(|error| format!("parity: {error}")));
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// The apps a fake repository's workspace manifest lists.
    const FAKE_APPS: &[&str] = &["apps/studio-settings", "apps/software", "apps/monitor", "apps/shell"];

    /// A repository kept in memory, whose workspace lists [`FAKE_APPS`] and
    /// a library.
    struct FakeRepo {
        manifest: String,
        files: BTreeMap<String, String>,
    }

    impl FakeRepo {
        fn new() -> Self {
            let members: Vec<String> = FAKE_APPS
                .iter()
                .chain(&["libs/crowbar-actions"])
                .map(|member| format!("\"{member}\""))
                .collect();
            Self {
                manifest: format!("[workspace]\nmembers = [{}]\n", members.join(", ")),
                files: BTreeMap::new(),
            }
        }

        fn write(&mut self, path: &str, source: &str) {
            self.files.insert(path.to_owned(), source.to_owned());
        }

        fn read(&self, path: &str) -> String {
            self.files[path].clone()
        }

        fn repo(&self) -> Repo {
            let manifest: toml::Table = toml::from_str(&self.manifest).unwrap();
            let files: Vec<(String, String)> = self
                .files
                .iter()
                .map(|(path, source)| (path.clone(), source.clone()))
                .collect();
            Repo::new(
                desktop_surfaces(Path::new("."), &manifest).unwrap(),
                &files,
                BTreeSet::new(),
            )
        }

        /// Every violation of `rule`, with no exception applied.
        fn check(&self, rule: &ParityRule) -> Vec<String> {
            let (mut violations, bypasses) = rule_findings(&self.repo(), rule);
            violations.extend(bypasses.iter().map(ToString::to_string));
            violations
        }

        /// Every violation of `rule` that no exception of [`EXCEPTIONS`]
        /// excuses.
        fn unexcused(&self, rule: &ParityRule) -> Vec<String> {
            let (mut violations, bypasses) = rule_findings(&self.repo(), rule);
            violations.extend(unexcused(&bypasses, EXCEPTIONS));
            violations
        }

        fn production_files(&self, path: &str) -> Vec<String> {
            self.repo()
                .production_files(path)
                .map(|file| file.path.clone())
                .collect()
        }
    }

    fn rule_for(action: &str) -> &'static ParityRule {
        COVERED_SURFACES
            .iter()
            .find(|rule| rule.actions.contains(&action))
            .unwrap()
    }

    fn rule_named(surface: &str) -> &'static ParityRule {
        COVERED_SURFACES.iter().find(|rule| rule.surface == surface).unwrap()
    }

    fn read(source: &str) -> ReadFile {
        let mut files = Repo::new(
            Vec::new(),
            &[("src/lib.rs".to_owned(), source.to_owned())],
            BTreeSet::new(),
        )
        .files;
        files.remove(0)
    }

    fn spells_it(file: &ReadFile, token: &str) -> bool {
        spells_token(file, token, &code_tokens(token))
    }

    fn writes(file: &ReadFile, code: &str) -> bool {
        written_in(file, &code_tokens(code))
    }

    const WALLPAPER_RULE: ParityRule = ParityRule {
        surface: "A rule over every desktop surface",
        actions: &[],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["store::ACTIVE_FILE_NAME"])],
        forbidden_files: &[],
        only_options: &[],
    };

    #[test]
    fn a_call_named_only_inside_a_string_is_not_a_call() {
        let delegating = "fn list() { let _ = crowbar_actions::services::list(); }\n";
        let pretending = "fn list() -> &'static str { \"use crowbar_actions::services::list( to read services\" }\n";
        let raw = "fn list() -> &'static str { r#\"crowbar_actions::services::list(\"# }\n";
        let commented = "// crowbar_actions::services::list()\nfn list() {}\n";
        let tested =
            "fn list() {}\n#[cfg(test)]\nmod tests { fn t() { let _ = crowbar_actions::services::list(); } }\n";
        let call = "crowbar_actions::services::list";
        assert!(makes_call(&read(delegating), call));
        assert!(makes_call(
            &read("fn list() { let _ = crowbar_actions :: services\n    :: list (); }\n"),
            call
        ));
        assert!(!makes_call(&read(pretending), call));
        assert!(!makes_call(&read(raw), call));
        assert!(!makes_call(&read(commented), call));
        assert!(!makes_call(&read(tested), call));
        let strings = read("let a = \"one\"; let b = \"two\";");
        assert!(writes(&strings, "let a =") && writes(&strings, "; let b ="));
        assert!(!writes(&strings, "one") && !writes(&strings, "two"));
    }

    #[test]
    fn an_import_is_no_call_and_a_call_is_found_through_the_use_that_names_it() {
        let save = "crowbar_actions::appearance::save_checked";
        let imported = concat!(
            "use crowbar_actions::appearance::{\n    self, AppearancePaths, NoAnimations, save_checked,\n};\n",
            "pub use crowbar_actions::appearance::save_checked as save;\n",
            "fn save_draft(paths: &AppearancePaths) { let _ = write_it_here(paths, &NoAnimations); }\n",
        );
        assert!(
            writes(&read(imported), "crowbar_actions::appearance") && writes(&read(imported), "save_checked"),
            "the tokens of the path are in the file, in its `use` items"
        );
        assert!(!makes_call(&read(imported), save), "a `use` item calls nothing");

        for calls in [
            "fn save() { let _ = crowbar_actions::appearance::save_checked(&paths, &draft); }\n",
            "fn save() { let _ = ::crowbar_actions::appearance::save_checked(&paths, &draft); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = appearance::save_checked(&paths, &draft); }\n",
            "use crowbar_actions::appearance::{self, AppearancePaths};\nfn save() { let _ = appearance::save_checked(&paths); }\n",
            "use crowbar_actions::{ErrorKind, appearance};\nfn save() { let _ = appearance\n    :: save_checked (&paths); }\n",
            "use crowbar_actions::appearance as look;\nfn save() { let _ = look::save_checked(&paths); }\n",
            "use crowbar_actions::appearance::save_checked;\nfn save() { let _ = save_checked(&paths); }\n",
            "use crowbar_actions::appearance::{AppearancePaths, save_checked as save_all};\nfn save() { let _ = save_all(&paths); }\n",
            "use crowbar_actions as actions;\nfn save() { let _ = actions::appearance::save_checked(&paths); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = appearance::save_checked::<NoAnimations>(&paths); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = guarded(&paths, appearance::save_checked); }\n",
            "fn save() { let _ = guarded(crowbar_actions::appearance::save_checked); }\n",
            "fn save() { let _ = guarded::<Paths>(crowbar_actions::appearance::save_checked, &paths); }\n",
            "fn save() { fn inner() { use crowbar_actions::appearance; appearance::save_checked(&paths); } inner(); }\n",
        ] {
            assert!(makes_call(&read(calls), save), "{calls}");
        }

        for calls_nothing in [
            "use crowbar_actions::appearance::save_checked;\nfn save() {}\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = appearance::save_checked; }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = (appearance::save_checked, 1); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = [appearance::save_checked]; }\n",
            "use crowbar_actions::appearance;\nfn save() { log!(\"{:?}\", appearance::save_checked); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = appearance::save_checked_later(&paths); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = appearance::load(&paths); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = guarded(appearance::save_checked.clone()); }\n",
            "use crowbar_actions::appearance;\nfn save() { let _ = my::appearance::save_checked(&paths); }\n",
            "mod appearance;\nfn save() { let _ = appearance::save_checked(&paths); }\n",
            "use crate::appearance;\nfn save() { let _ = appearance::save_checked(&paths); }\n",
            "use crowbar_theme::appearance;\nfn save() { let _ = appearance::save_checked(&paths); }\n",
            "fn save() { let _ = save_checked(&paths); }\n",
            "fn save(appearance: &Appearance) { let _ = appearance.save_checked(&paths); }\n",
            "fn save() -> &'static str { \"crowbar_actions::appearance::save_checked(\" }\n",
            "// crowbar_actions::appearance::save_checked(&paths)\nfn save() {}\n",
            "fn save() {}\n#[cfg(test)]\nmod tests { fn t() { crowbar_actions::appearance::save_checked(&paths); } }\n",
        ] {
            assert!(!makes_call(&read(calls_nothing), save), "{calls_nothing}");
        }

        assert!(!makes_call(
            &read("fn save() { crowbar_actions::appearance::save_checked(); }\n"),
            "save_checked("
        ));
        assert!(!makes_call(&read("fn save() { save_checked(); }\n"), ""));
    }

    #[test]
    fn every_required_call_is_the_full_path_of_a_function() {
        for rule in COVERED_SURFACES {
            for (file, calls) in rule.required_calls {
                assert!(!calls.is_empty(), "[{}] {file} is asked for no call", rule.surface);
                for call in *calls {
                    let tokens = code_tokens(call);
                    let names = path_names(&tokens);
                    assert!(
                        names.as_ref().is_some_and(|names| names.len() >= 2),
                        "[{}] {call:?} is not the path of a function in a crate",
                        rule.surface
                    );
                }
            }
        }
    }

    #[test]
    fn a_drawer_clone_reaches_the_git_action_only_through_the_launcher() {
        let mut fake = FakeRepo::new();
        let rule = rule_for("GitClone");
        let effect = "apps/shell/src/drawer/effects.rs";
        let launcher = "base/launcher/src/main.rs";
        let direct = "fn start() { crowbar_actions::git::check_clone_destination(args, home); crowbar_actions::git::clone_repository(args, env, cancelled); }";
        fake.write(effect, direct);
        fake.write(launcher, "fn main() {}");
        let errors = fake.check(rule);
        assert!(
            errors
                .iter()
                .any(|line| line.contains(effect) && line.contains("clone_project"))
        );
        assert!(
            errors
                .iter()
                .any(|line| line.contains(launcher) && line.contains("clone_repository"))
        );
        fake.write(
            effect,
            "fn start() { crate::launcher_client::git::plan_clone(client, args); crate::launcher_client::git::clone_project(client, job); }",
        );
        fake.write(launcher, direct);
        assert!(fake.check(rule).is_empty());
        fake.write("apps/shell/src/launcher_client/git.rs", direct);
        let errors = fake.check(rule);
        assert_eq!(errors.len(), 2);
        for (error, call) in errors.iter().zip(["clone_repository", "check_clone_destination"]) {
            assert!(error.contains("forbidden") && error.contains(call), "{error}");
        }
    }

    #[test]
    fn a_surface_that_keeps_its_import_and_drops_its_call_fails_its_rule() {
        let mut fake = FakeRepo::new();
        let page = "apps/studio-settings/src/pages/appearance.rs";
        let delegating = concat!(
            "use crowbar_actions::appearance::{self, AppearancePaths, NoAnimations};\n",
            "fn load(paths: &AppearancePaths) { let _ = appearance::load_for_edit(paths); }\n",
            "fn save(paths: &AppearancePaths) { let _ = appearance::save_checked(paths, &NoAnimations); }\n",
            "fn list(paths: &AppearancePaths) { let _ = appearance::theme_catalog(paths); }\n",
            "fn apply(paths: &AppearancePaths) { let _ = appearance::save_catalog_checked(paths, &NoAnimations); }\n",
        );
        let history = "apps/studio-settings/src/pages/appearance/history/records.rs";
        let history_calls = concat!(
            "use crowbar_actions::appearance;\n",
            "fn browse() { appearance::history(); appearance::history_scene(); }\n",
            "fn edit() { appearance::pin(); appearance::remove_history(); appearance::restore(); appearance::undo(); }\n",
        );
        let profiles = "apps/studio-settings/src/pages/appearance/profiles.rs";
        let profile_calls = concat!(
            "use crowbar_actions::appearance::profiles;\n",
            "fn browse() { profiles::list(); profiles::compare(); }\n",
            "fn edit() { profiles::save(); profiles::apply(); }\n",
        );
        fake.write(profiles, profile_calls);
        fake.write(history, history_calls);
        fake.write(page, delegating);
        fake.write(
            "apps/studio-settings/src/main.rs",
            "use crowbar_actions::watch::{AppearanceWatcher, WatchHandle};\nfn watch() { let _ = AppearanceWatcher::spawn_with_catalog(paths, |_| true); }\n",
        );
        for app in &FAKE_APPS[1..] {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        fake.write(&format!("{LAUNCHER_SOURCE}/app.rs"), "pub fn run() {}\n");
        let rule = rule_for("AppearanceSet");
        assert_eq!(fake.check(rule), Vec::<String>::new());
        for call in ["list", "compare", "save", "apply"] {
            let token = format!("profiles::{call}()");
            fake.write(profiles, &profile_calls.replace(&token, "local_change()"));
            let violations = fake.check(rule);
            assert_eq!(violations.len(), 1, "{call}: {violations:?}");
            assert!(violations[0].contains(&format!("crowbar_actions::appearance::profiles::{call}")));
        }
        fake.write(profiles, profile_calls);
        for call in ["history", "history_scene", "pin", "remove_history", "restore", "undo"] {
            let token = format!("appearance::{call}()");
            fake.write(history, &history_calls.replace(&token, "local_change()"));
            let violations = fake.check(rule);
            assert_eq!(violations.len(), 1, "{call}: {violations:?}");
            assert!(violations[0].contains(&format!("crowbar_actions::appearance::{call}")));
        }
        fake.write(history, history_calls);

        fake.write(
            page,
            &delegating.replace("appearance::save_checked(paths, &NoAnimations)", "write_it_here(paths)"),
        );
        assert_eq!(
            fake.check(rule),
            [
                "[Studio Settings — Appearance] apps/studio-settings/src/pages/appearance.rs must delegate through crowbar-actions (missing 'crowbar_actions::appearance::save_checked')"
            ]
        );

        fake.write(page, delegating);
        fake.write(
            "apps/studio-settings/src/main.rs",
            "use crowbar_actions::watch::{AppearanceWatcher, WatchHandle};\nfn watch() -> Option<AppearanceWatcher> { None }\n",
        );
        assert_eq!(
            fake.check(rule),
            [
                "[Studio Settings — Appearance] apps/studio-settings/src/main.rs must delegate through crowbar-actions (missing 'crowbar_actions::watch::AppearanceWatcher::spawn_with_catalog')"
            ]
        );
    }

    #[test]
    fn a_token_is_spelled_in_a_string_or_written_as_code_whatever_space_stands_between_its_parts() {
        let file = read(concat!(
            "fn run(p: &Paths) {\n",
            "    let _ = std::fs::write(p\n        .input_lock_path (), \"{}\");\n",
            "    let _ = Command::new(\"/usr/bin/sudo\").args([\"sv\", \"-n\"]);\n",
            "    let _ = json!({ \"op\" : \"launch\" });\n",
            "    let _ = r#\"say \"sudo\" twice\"#;\n",
            "    let _ = crowbar_windows_v1::bind();\n",
            "    let _ = ThemeStore::new_at(p);\n",
            "    let _ = self.power.lock();\n",
            "}\n",
        ));
        for spelled in [
            "lock_path(",
            "/usr/bin/sudo",
            "\"sv\"",
            "\"-n\"",
            "\"op\": \"launch\"",
            "\"op\":\"launch\"",
            "\"sudo\"",
            "crowbar_windows_",
            "ThemeStore::new",
            "power.lock",
        ] {
            assert!(spells_it(&file, spelled), "{spelled}");
        }
        for not_spelled in [
            "InputPaths::lock_path",
            "/usr/bin/sv",
            "\"s\"",
            "\"-\"",
            "\"op\": \"launch\", ",
            "\"launch\": \"op\"",
            "\"usr\"",
            "crowbar_windows_v2",
            "Store::new_a(",
            "power.json",
        ] {
            assert!(!spells_it(&file, not_spelled), "{not_spelled}");
        }
    }

    #[test]
    fn every_token_and_call_of_the_rules_is_read_whole() {
        let without_space = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        for rule in COVERED_SURFACES {
            let tokens = rule.forbidden_writes.iter().flat_map(|(_, tokens)| tokens.iter());
            let calls = rule.required_calls.iter().flat_map(|(_, calls)| calls.iter());
            for text in tokens.chain(calls) {
                assert!(!text.is_empty() && !text.contains('\n'), "[{}] {text:?}", rule.surface);
                assert_eq!(
                    without_space(&spelled(&code_tokens(text))),
                    without_space(text),
                    "[{}] {text:?} is not read as it is written",
                    rule.surface
                );
            }
        }
        for exception in EXCEPTIONS {
            assert!(
                COVERED_SURFACES.iter().any(|rule| rule.surface == exception.rule
                    && rule
                        .forbidden_writes
                        .iter()
                        .any(|(_, tokens)| tokens.contains(&exception.token))),
                "the exception for {} names a rule and a token that no rule has",
                exception.file
            );
        }
    }

    #[test]
    fn parity_checker_fails_when_an_app_or_the_launcher_speaks_to_another_desktop() {
        let mut fake = FakeRepo::new();
        let sources: Vec<String> = FAKE_APPS
            .iter()
            .map(|app| format!("{app}/src/main.rs"))
            .chain([format!("{LAUNCHER_SOURCE}/app.rs")])
            .collect();
        let native = "pub fn run() {}\n#[cfg(test)]\nmod tests { const ACT: &str = \"systemctl restart foo\"; }\n";
        for source in &sources {
            fake.write(source, native);
        }
        let rule = rule_named("The desktop is Fulcrum on Void");
        assert_eq!(fake.check(rule), Vec::<String>::new());

        for (token, foreign) in [
            (
                "hyprctl",
                "pub fn run() { let _ = std::process::Command::new(\"/usr/bin/hyprctl\"); }\n",
            ),
            (
                "HYPRLAND_INSTANCE_SIGNATURE",
                "pub fn run() { let _ = std::env::var(\"HYPRLAND_INSTANCE_SIGNATURE\"); }\n",
            ),
            (
                "systemctl",
                "pub fn run() { let _ = std::process::Command::new(\"systemctl\"); }\n",
            ),
            (
                "systemd-run",
                "pub fn run() { let _ = std::process::Command::new(\"/usr/bin/systemd-run\"); }\n",
            ),
        ] {
            for source in &sources {
                fake.write(source, foreign);
                let violations = fake.check(rule);
                assert_eq!(violations.len(), 1, "{violations:?}");
                assert!(
                    violations[0].contains(source.as_str()) && violations[0].contains(token),
                    "the rule must fail when {source} names {token}: {violations:?}"
                );
                fake.write(source, native);
            }
        }

        fake.write("apps/shell/src/compositor/hyprland.rs", "pub fn run() {}\n");
        let violations = fake.check(rule);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("hyprland.rs"), "{violations:?}");
    }

    #[test]
    fn a_legacy_file_that_is_there_is_a_violation_whatever_it_holds() {
        let mut fake = FakeRepo::new();
        for app in FAKE_APPS {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        fake.write(&format!("{LAUNCHER_SOURCE}/app.rs"), "pub fn run() {}\n");
        let rule = rule_named("The desktop is Fulcrum on Void");
        let mut repo = fake.repo();
        assert_eq!(rule_findings(&repo, rule).0, Vec::<String>::new());
        repo.present.insert("apps/studio-settings/src/session.rs".to_owned());
        assert_eq!(
            rule_findings(&repo, rule).0,
            [
                "[The desktop is Fulcrum on Void] legacy file still exists and must stay removed: apps/studio-settings/src/session.rs"
            ]
        );
    }

    #[test]
    fn parity_checker_fails_when_a_surface_speaks_the_windows_protocol_itself() {
        let mut fake = FakeRepo::new();
        for app in FAKE_APPS {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        let rule = rule_for("WindowsFocus");
        assert!(fake.check(rule).is_empty());

        fake.write(
            "apps/monitor/src/main.rs",
            "use crowbar_actions::windows;\nfn main() { let _ = windows::list; }\n",
        );
        assert!(fake.check(rule).is_empty());

        for (rogue, token) in [
            (
                "use fulcrum_wire::protocol::crowbar_windows_v1::crowbar_windows_v1;\n",
                "crowbar_windows_",
            ),
            (
                "const S: &str = \"/run/crowbar-apps/actions\";\n",
                "/run/crowbar-apps/actions",
            ),
            (
                "fn s() -> Option<String> { std::env::var(\"CROWBAR_ACTIONS_SOCKET\").ok() }\n",
                "CROWBAR_ACTIONS_SOCKET",
            ),
        ] {
            fake.write("apps/shell/src/main.rs", rogue);
            let violations = fake.check(rule);
            assert!(
                violations
                    .iter()
                    .any(|v| v.contains("apps/shell/src/main.rs") && v.contains(token)),
                "the windows rule must fail when the shell says {token}: {violations:?}"
            );
        }
    }

    #[test]
    fn default_apps_requires_both_actions_and_the_watch_and_forbids_a_second_writer() {
        let mut fake = FakeRepo::new();
        let rule = rule_for("DefaultAppsSet");
        let page = "apps/studio-settings/src/pages/default_apps.rs";
        let calls = "use crowbar_actions::default_apps;\nuse crowbar_actions::watch::DefaultAppsWatcher;\n\
                     fn page() { default_apps::get(p); default_apps::set(p, a); DefaultAppsWatcher::spawn_with(p, f); }\n";
        for app in FAKE_APPS {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        fake.write("base/launcher/src/main.rs", "fn main() {}\n");
        fake.write(page, calls);
        fake.write(
            "apps/monitor/src/main.rs",
            "fn main() { print!(\"Read ~/.config/mimeapps.list here.\"); }",
        );
        assert!(fake.check(rule).is_empty());
        for call in ["get", "set", "spawn_with"] {
            fake.write(page, &calls.replace(&format!("::{call}("), "::local("));
            let errors = fake.check(rule);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains(&format!("::{call}")));
        }
        fake.write(page, calls);
        for path in [
            "\"mimeapps.list\"",
            "\".config/mimeapps.list\"",
            "p.personal_mimeapps()",
        ] {
            fake.write(
                "apps/monitor/src/main.rs",
                &format!("fn save() {{ std::fs::write({path}, []); }}"),
            );
            let errors = fake.check(rule);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains("apps/monitor/src/main.rs"));
        }
    }

    #[test]
    fn parity_checker_fails_when_an_app_or_the_launcher_reads_a_launcher_entry_itself() {
        let mut fake = FakeRepo::new();
        let sources: Vec<String> = FAKE_APPS
            .iter()
            .map(|app| format!("{app}/src/main.rs"))
            .chain([format!("{LAUNCHER_SOURCE}/entries.rs")])
            .collect();
        let delegating = "pub fn listed(text: &str) -> bool { crowbar_actions::apps::parse_desktop_entry(String::new(), \"/a\".into(), text, \"en_US\").is_some() }\n\
                          #[cfg(test)]\nmod tests { const ENTRY: &str = \"[Desktop Entry]\\nName=A\\n\"; }\n";
        for source in &sources {
            fake.write(source, delegating);
        }
        let reader = "pub fn in_main_group(line: &str) -> bool { line == \"[Desktop Entry]\" }\n";
        fake.write("libs/crowbar-actions/src/apps.rs", reader);
        let rule = rule_named("Launcher entries");
        assert_eq!(fake.check(rule), Vec::<String>::new());

        for source in &sources {
            fake.write(source, reader);
            let violations = fake.check(rule);
            assert_eq!(violations.len(), 1, "{violations:?}");
            assert!(
                violations[0].contains(source.as_str()) && violations[0].contains("[Desktop Entry]"),
                "the launcher entries rule must fail when {source} reads an entry itself: {violations:?}"
            );
            fake.write(source, delegating);
        }
    }

    #[test]
    fn parity_checker_fails_when_the_launcher_stops_applying_a_theme_through_crowbar_actions() {
        let mut fake = FakeRepo::new();
        let person_state = format!("{LAUNCHER_SOURCE}/person_state.rs");
        let delegating = "pub fn apply(p: &P) { let _ = crowbar_actions::appearance::apply_theme_result(p, \"nord\", None); }\n\
                          pub fn cycle(p: &P) { let _ = crowbar_actions::appearance::cycle_background_result(p); }\n\
                          pub fn set(p: &P) { let _ = crowbar_actions::appearance::set_background_for(p, \"nord\", \"quiet-signal.png\"); }\n";
        fake.write(&person_state, delegating);
        let rule = rule_named("The shell's theme switcher");
        assert_eq!(fake.check(rule), Vec::<String>::new());

        fake.write(
            &person_state,
            &delegating.replace("set_background_for", "apply_theme_result"),
        );
        let violations = fake.check(rule);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("crowbar_actions::appearance::set_background_for"));

        fake.write(&person_state, "pub fn apply() {}\n");
        let violations = fake.check(rule);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("crowbar_actions::appearance::apply_theme_result")),
            "the theme rule must fail when the launcher stops calling crowbar-actions: {violations:?}"
        );

        fake.files.remove(&person_state);
        assert_eq!(
            fake.check(rule),
            ["[The shell's theme switcher] required source file missing: base/launcher/src/person_state.rs"]
        );
    }

    #[test]
    fn live_switcher_cannot_bypass_favorite_and_trial_actions() {
        let mut fake = FakeRepo::new();
        let rule = rule_named("Live switcher choices");
        for (file, calls) in rule.required_calls {
            let source = calls
                .iter()
                .map(|call| format!("fn run_{}() {{ {call}(); }}\n", call.rsplit("::").next().unwrap()))
                .collect::<String>();
            fake.write(file, &source);
        }
        assert!(fake.check(rule).is_empty());
        for (file, calls) in rule.required_calls {
            for call in *calls {
                let source = fake.read(file);
                fake.write(file, &source.replace(call, "local_change"));
                let violations = fake.check(rule);
                assert_eq!(violations.len(), 1, "{violations:?}");
                assert!(violations[0].contains(call));
                fake.write(file, &source);
            }
        }
    }

    #[test]
    fn every_action_id_is_covered_by_a_parity_rule() {
        let declared = [
            (
                "libs/crowbar-actions/src/lib.rs".to_owned(),
                "mod describe;\npub use describe::ActionId;\n".to_owned(),
            ),
            (
                "libs/crowbar-actions/src/describe/mod.rs".to_owned(),
                concat!(
                    "#[cfg(test)]\nmod tests;\n",
                    "/// enum ActionId { InAComment }\n",
                    "const NOTE: &str = \"pub enum ActionId { InAString }\";\n",
                    "pub enum ActionIdentity { Other }\n",
                    "#[derive(Clone, Copy)]\n",
                    "pub enum ActionId {\n",
                    "    AppearanceGet,\n",
                    "    // Commented,\n",
                    "    #[serde(rename = \"appearance set\")]\n",
                    "    AppearanceSet,\n",
                    "    AppsStart { id: String, args: Vec<String> },\n",
                    "    AppsList(u8, u8),\n",
                    "    PowerOff = 7,\n",
                    "    #[cfg(test)]\n",
                    "    ForTests,\n",
                    "    PowerSleep\n",
                    "}\n",
                    "impl ActionId { pub const COUNT: usize = 6; }\n",
                )
                .to_owned(),
            ),
            (
                "libs/crowbar-actions/src/describe/tests.rs".to_owned(),
                "pub enum ActionId { OnlyInATest }\n".to_owned(),
            ),
        ];
        let ids = declared_variants(&declared, "ActionId").unwrap();
        assert_eq!(
            ids,
            [
                "AppearanceGet",
                "AppearanceSet",
                "AppsStart",
                "AppsList",
                "PowerOff",
                "PowerSleep"
            ]
        );
        assert_eq!(
            declared_variants(&declared[..1], "ActionId"),
            Err("no file declares `enum ActionId`".to_owned())
        );
        let mut twice = declared.to_vec();
        twice[0].1.push_str("pub enum ActionId { Again }\n");
        assert_eq!(
            declared_variants(&twice, "ActionId"),
            Err("`enum ActionId` is declared in `libs/crowbar-actions/src/lib.rs` and `libs/crowbar-actions/src/describe/mod.rs`".to_owned())
        );

        let rule = |surface: &'static str, actions: &'static [&'static str]| ParityRule {
            surface,
            actions,
            required_calls: &[],
            forbidden_writes: &[],
            forbidden_files: &[],
            only_options: &[],
        };
        let rules = [
            rule("Appearance", &["AppearanceGet", "AppearanceSet"]),
            rule("Apps", &["AppsStart", "AppsList"]),
            rule("Power", &["PowerOff", "PowerSleep"]),
            rule("No action of its own", &[]),
        ];
        assert_eq!(action_errors(&rules, &ids), Vec::<String>::new());

        assert_eq!(
            action_errors(&rules[..2], &ids),
            [
                "`ActionId::PowerOff` has no ParityRule in COVERED_SURFACES (xtask/src/parity.rs)",
                "`ActionId::PowerSleep` has no ParityRule in COVERED_SURFACES (xtask/src/parity.rs)",
            ]
        );
        let mut with_a_new_id = ids.clone();
        with_a_new_id.push("PowerRestart".to_owned());
        assert_eq!(
            action_errors(&rules, &with_a_new_id),
            ["`ActionId::PowerRestart` has no ParityRule in COVERED_SURFACES (xtask/src/parity.rs)"]
        );
        assert_eq!(
            action_errors(&rules, &ids[..5]),
            ["[Power] names the action `PowerSleep`, and `ActionId` has no such variant"]
        );

        let named: Vec<String> = COVERED_SURFACES
            .iter()
            .flat_map(|rule| rule.actions.iter().map(|action| (*action).to_owned()))
            .collect();
        assert_eq!(action_errors(COVERED_SURFACES, &named), Vec::<String>::new());
        let mut one_more = named.clone();
        one_more.push("WindowsResize".to_owned());
        assert_eq!(
            action_errors(COVERED_SURFACES, &one_more),
            ["`ActionId::WindowsResize` has no ParityRule in COVERED_SURFACES (xtask/src/parity.rs)"]
        );
        let unknown = action_errors(COVERED_SURFACES, &named[1..]);
        assert_eq!(unknown.len(), 1, "{unknown:?}");
        assert!(
            unknown[0].ends_with(&format!(
                "names the action `{}`, and `ActionId` has no such variant",
                named[0]
            )),
            "{unknown:?}"
        );
    }

    #[test]
    fn a_test_module_in_a_file_of_its_own_is_not_scanned() {
        let mut fake = FakeRepo::new();
        fake.write("state/mod.rs", "fn real() {}\n#[cfg(test)]\nmod tests;\n");
        fake.write("state/tests.rs", "mod more;\nfn fixture() {}\n");
        fake.write("state/tests/more.rs", "fn fixture() {}\n");
        assert_eq!(fake.production_files("state"), ["state/mod.rs"]);
    }

    #[test]
    fn a_file_is_test_code_when_the_mod_that_declares_it_is_under_cfg_test_whatever_its_name() {
        let mut fake = FakeRepo::new();
        for app in FAKE_APPS {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        let src = "apps/shell/src";
        let rogue =
            "pub fn rogue(d: &D) { let _ = std::fs::write(d.join(crowbar_theme::store::ACTIVE_FILE_NAME), []); }\n";
        let quiet = "pub fn quiet() {}\n";
        let main = "mod agent;\n#[cfg(test)]\nmod tree_tests;\nmod tests;\nfn main() {}\n";
        let agent = "// mod contract;\n\
            const NOTE: &str = \"mod contract; mod controller_tests;\";\n\
            #[cfg(test)]\nmod controller_tests;\n\
            mod controller;\n\
            #[cfg(test)]\n#[expect(dead_code, reason = \"a fixture\")]\npub(crate) mod contract;\n";
        fake.write(&format!("{src}/main.rs"), main);
        fake.write(&format!("{src}/tests.rs"), quiet);
        fake.write(&format!("{src}/tree_tests.rs"), rogue);
        fake.write(&format!("{src}/agent/mod.rs"), agent);
        fake.write(&format!("{src}/agent/contract.rs"), rogue);
        fake.write(
            &format!("{src}/agent/controller_tests.rs"),
            &format!("mod cases;\n{rogue}"),
        );
        fake.write(&format!("{src}/agent/controller_tests/cases.rs"), rogue);
        fake.write(
            &format!("{src}/agent/controller.rs"),
            "#[cfg(test)]\nmod probe;\npub fn quiet() {}\n",
        );
        fake.write(&format!("{src}/agent/controller/probe.rs"), rogue);
        fake.write(&format!("{src}/agent/undeclared.rs"), quiet);

        assert_eq!(
            fake.production_files(src),
            [
                "agent/controller.rs",
                "agent/mod.rs",
                "agent/undeclared.rs",
                "main.rs",
                "tests.rs"
            ]
            .map(|file| format!("{src}/{file}"))
        );
        assert_eq!(fake.check(&WALLPAPER_RULE), Vec::<String>::new());

        for (file, declaring, production) in [
            ("tests.rs", "main.rs", main.to_owned()),
            ("agent/undeclared.rs", "agent/mod.rs", agent.to_owned()),
            (
                "tree_tests.rs",
                "main.rs",
                main.replace("#[cfg(test)]\nmod tree_tests;", "mod tree_tests;"),
            ),
            (
                "agent/controller_tests.rs",
                "agent/mod.rs",
                agent.replace("#[cfg(test)]\nmod controller_tests;", "mod controller_tests;"),
            ),
        ] {
            let was = fake.read(&format!("{src}/{file}"));
            let declared = fake.read(&format!("{src}/{declaring}"));
            fake.write(&format!("{src}/{file}"), rogue);
            fake.write(&format!("{src}/{declaring}"), &production);
            let violations = fake.check(&WALLPAPER_RULE);
            assert!(
                violations
                    .iter()
                    .any(|v| v.contains(&format!("apps/shell/src/{file}:"))),
                "{file} is production code and must be scanned: {violations:?}"
            );
            fake.write(&format!("{src}/{file}"), &was);
            fake.write(&format!("{src}/{declaring}"), &declared);
        }
        assert_eq!(fake.check(&WALLPAPER_RULE), Vec::<String>::new());
    }

    #[test]
    fn every_exception_still_excuses_a_bypass() {
        let exception = |file: &'static str, token: &'static str| Exception {
            surface: "Viewer",
            rule: "A rule over every desktop surface",
            file,
            token,
            bypasses: "It saves the image the person is viewing with a writer of its own.",
        };
        let mut fake = FakeRepo::new();
        for app in FAKE_APPS {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        fake.write(
            "apps/monitor/src/wallpaper.rs",
            "pub fn rogue(d: &D) { let _ = std::fs::write(d.join(crowbar_theme::store::ACTIVE_FILE_NAME), []); }\n",
        );
        let rules = [WALLPAPER_RULE];
        let excused = [exception("apps/monitor/src/wallpaper.rs", "store::ACTIVE_FILE_NAME")];
        assert_eq!(parity_errors(&fake.repo(), &rules, &excused), Vec::<String>::new());
        assert_eq!(
            parity_errors(&fake.repo(), &rules, &[]),
            [
                "[A rule over every desktop surface] apps/monitor/src/wallpaper.rs: contains forbidden direct-write/command token 'store::ACTIVE_FILE_NAME'"
            ]
        );

        for stale in [
            exception("apps/monitor/src/main.rs", "store::ACTIVE_FILE_NAME"),
            exception("apps/monitor/src/wallpaper.rs", "active.json"),
            Exception {
                rule: "Another rule",
                ..exception("apps/monitor/src/wallpaper.rs", "store::ACTIVE_FILE_NAME")
            },
        ] {
            let errors = parity_errors(&fake.repo(), &rules, &[stale]);
            assert_eq!(errors.len(), 2, "{errors:?}");
            assert!(
                errors[0].contains("apps/monitor/src/wallpaper.rs: contains forbidden"),
                "{errors:?}"
            );
            assert!(
                errors[1].starts_with("Viewer no longer trips [")
                    && errors[1].ends_with("remove its exception from EXCEPTIONS"),
                "{errors:?}"
            );
        }

        fake.write("apps/monitor/src/wallpaper.rs", "pub fn quiet() {}\n");
        assert_eq!(
            parity_errors(&fake.repo(), &rules, &excused),
            [
                "Viewer no longer trips [A rule over every desktop surface] with 'store::ACTIVE_FILE_NAME' in apps/monitor/src/wallpaper.rs (It saves the image the person is viewing with a writer of its own.): remove its exception from EXCEPTIONS"
            ]
        );

        let unnamed = Exception {
            surface: "",
            ..exception("apps/monitor/src/wallpaper.rs", "store::ACTIVE_FILE_NAME")
        };
        let unexplained = Exception {
            bypasses: "",
            ..exception("apps/monitor/src/wallpaper.rs", "store::ACTIVE_FILE_NAME")
        };
        for incomplete in [unnamed, unexplained] {
            let errors = stale_exception_errors(&[], &[incomplete]);
            assert_eq!(errors.len(), 2, "{errors:?}");
            assert_eq!(
                errors[0],
                "the exception for apps/monitor/src/wallpaper.rs must name its app and say what the file does itself"
            );
        }
    }

    #[test]
    fn every_app_the_workspace_lists_is_scanned_and_nothing_else() {
        let root = crate::repo_root().unwrap();
        let listed = desktop_surfaces(&root, &manifests::read_toml(&root.join("Cargo.toml")).unwrap()).unwrap();
        for surface in [
            "apps/studio-settings/src",
            "apps/theme-studio/src",
            "apps/shell/src",
            LAUNCHER_SOURCE,
        ] {
            assert!(
                listed.iter().any(|s| s == surface),
                "{surface} is not scanned: {listed:?}"
            );
        }
        assert!(
            listed.iter().all(|s| s.starts_with("apps/") || s == LAUNCHER_SOURCE),
            "more than the apps and the launcher is scanned: {listed:?}"
        );

        let mut fake = FakeRepo::new();
        for app in FAKE_APPS {
            fake.write(&format!("{app}/src/main.rs"), "fn main() {}\n");
        }
        let rogue =
            "pub fn rogue(d: &D) { let _ = std::fs::write(d.join(crowbar_theme::store::ACTIVE_FILE_NAME), []); }\n";
        for unlisted in ["apps/new-app/src", "libs/crowbar-actions/src"] {
            fake.write(&format!("{unlisted}/lib.rs"), rogue);
        }
        assert_eq!(fake.check(&WALLPAPER_RULE), Vec::<String>::new());

        fake.manifest =
            "[workspace]\nmembers = [\"apps/shell\", \"apps/new-app\", \"libs/crowbar-actions\"]\n".to_owned();
        let violations = fake.check(&WALLPAPER_RULE);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(
            violations[0].contains("apps/new-app/src/lib.rs") && violations[0].contains("store::ACTIVE_FILE_NAME"),
            "{violations:?}"
        );

        let no_apps: toml::Table = toml::from_str("[workspace]\nmembers = [\"libs/crowbar-actions\"]\n").unwrap();
        assert_eq!(
            desktop_surfaces(Path::new("."), &no_apps),
            Err("the workspace manifest lists no apps/* member".to_owned())
        );
        let no_members: toml::Table = toml::from_str("[package]\nname = \"alone\"\n").unwrap();
        assert_eq!(
            desktop_surfaces(Path::new("."), &no_members),
            Err("the workspace manifest lists no members".to_owned())
        );

        fake.manifest = "[workspace]\nmembers = [\"apps/empty\", \"libs/crowbar-actions\"]\n".to_owned();
        fake.files.retain(|path, _| !path.starts_with(LAUNCHER_SOURCE));
        assert_eq!(
            fake.check(&WALLPAPER_RULE),
            [
                "[A rule over every desktop surface] no Rust source files found under [\"apps/empty/src\", \"base/launcher/src\"]"
            ]
        );
    }

    #[test]
    fn parity_checker_expands_workspace_member_patterns_to_scan_every_matching_app() {
        let root = std::env::temp_dir().join(format!("xtask-parity-glob-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let full = root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, text).unwrap();
        };
        write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"apps/*\", \"libs/crowbar-actions\"]\nexclude = [\"apps/excluded\"]\n",
        );
        write("apps/clean/Cargo.toml", "[package]\nname = \"clean\"\n");
        write("apps/clean/src/main.rs", "fn main() {}\n");
        write("apps/rogue/Cargo.toml", "[package]\nname = \"rogue\"\n");
        write(
            "apps/rogue/src/main.rs",
            "fn main() { let _ = crowbar_theme::store::ACTIVE_FILE_NAME; }\n",
        );
        write("apps/excluded/Cargo.toml", "[package]\nname = \"excluded\"\n");
        write(
            "apps/excluded/src/main.rs",
            "fn main() { let _ = crowbar_theme::store::ACTIVE_FILE_NAME; }\n",
        );
        write(
            "apps/not-a-crate/src/main.rs",
            "fn main() { let _ = crowbar_theme::store::ACTIVE_FILE_NAME; }\n",
        );
        write("base/launcher/src/main.rs", "fn main() {}\n");

        let repo = read_repo(&root, &[WALLPAPER_RULE]).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        let violations = parity_errors(&repo, &[WALLPAPER_RULE], &[]);
        assert_eq!(
            violations,
            [
                "[A rule over every desktop surface] apps/rogue/src/main.rs: contains forbidden direct-write/command token 'store::ACTIVE_FILE_NAME'"
            ]
        );
    }

    #[test]
    fn production_source_strips_cfg_test_modules_and_comments_but_keeps_production_strings() {
        let sample = r###"
// Comment mentioning "input.json" and "power.json" is ignored.
/* Block comment mentioning "active.json" /* nested */ is ignored. */
#[cfg(test)]
use something::TestHelper;

#[cfg(test)]
mod external_tests;

pub fn real_code() {
    let _ = "input.json";
    let _ = r#"configure_power // inside raw string"#;
}

#[cfg(test)]
mod tests {
    fn helper() {
        let _ = "power.json";
        let _ = "{ unbalanced brace in string";
    }
}
"###;
        let prod = read(sample);
        assert!(spells_it(&prod, "\"input.json\""), "must keep production string");
        assert!(
            prod.strings.contains("\"configure_power // inside raw string\""),
            "must keep raw string verbatim"
        );
        assert!(
            spells_it(&prod, "configure_power"),
            "must find a token inside a raw string"
        );
        assert!(!spells_it(&prod, "active.json"), "must strip block comments");
        assert!(!spells_it(&prod, "power.json"), "must strip line comments");
        assert!(
            !spells_it(&prod, "\"power.json\""),
            "must strip #[cfg(test)] mod tests even with braces inside strings"
        );
        assert!(!spells_it(&prod, "TestHelper") && !spells_it(&prod, "external_tests"));
    }

    #[test]
    fn a_quote_in_a_character_literal_opens_no_string() {
        let sample = "pub fn bare<'a>(text: &'a str) -> &'a str { text.trim_matches('\"').trim_matches('\\'') }\n\
            #[cfg(test)]\nmod tests { const FILE: &str = \"power.json\"; }\n\
            pub const KEPT: &str = \"input.json\";\n";
        let prod = read(sample);
        assert!(!spells_it(&prod, "power.json"), "{}", prod.spelling);
        assert!(
            writes(&prod, "text.trim_matches('\"').trim_matches('\\'')"),
            "{}",
            prod.spelling
        );
        assert!(
            writes(&prod, "pub const KEPT: &str = \"input.json\";"),
            "{}",
            prod.spelling
        );
        assert_eq!(prod.strings, "\"input.json\"\n");
    }

    #[test]
    fn production_source_strips_everything_under_cfg_test_and_nothing_after_it() {
        let sample = r###"
#[cfg(test)]
fn probe<'a>(given: &'a str) -> &'a str { let _ = "fn.json"; given }
#[cfg(test)]
pub(crate) const PROBE: &str = "const.json";
#[cfg(test)]
const TABLE: [(&str, char); 3] = [("table.json", ';'), ("brace.json", '}'), ("quote.json", '\'')];
#[cfg(test)]
pub const fn built() -> Probe { Probe { name: "const-fn.json" } }
#[cfg(test)]
static NAMED: Probe = Probe { name: "static.json" };
#[cfg(test)]
use fixtures::{one, two};
#[cfg(test)]
#[expect(dead_code, reason = "]; attribute.json")]
struct Fixture { name: &'static str }
#[cfg(test)]
struct Unit;
#[cfg(test)]
impl Fixture { fn name(&self) -> &'static str { "impl.json" } }
#[cfg(test)]
thread_local! { static PROBES: Cell<&'static str> = const { Cell::new("macro.json") }; }
pub const KEPT_AFTER_ITEMS: &str = "stays-after-items.json";
pub struct Real {
    #[cfg(test)]
    probe: Option<Probe>,
    kept_field: u8,
}
pub enum Kind {
    #[cfg(test)]
    Probe { name: &'static str },
    KeptVariant,
}
pub fn real_code(given: &str) -> &str {
    #[cfg(test)]
    PROBES.with(|probes| probes.set("statement.json"));
    #[cfg(test)]
    let _ = Probe { name: "let.json" };
    let _ = "stays-in-body.json";
    match given {
        #[cfg(test)]
        "arm.json" => { "arm-body.json" }
        #[cfg(test)]
        "short-arm.json" => given,
        _ => "stays-in-match.json",
    }
}
#[cfg(test)]
"###;
        let prod = read(sample);
        for stripped in [
            "fn.json",
            "const.json",
            "table.json",
            "brace.json",
            "quote.json",
            "const-fn.json",
            "static.json",
            "fixtures",
            "attribute.json",
            "Fixture",
            "Unit",
            "impl.json",
            "macro.json",
            "probe",
            "Probe",
            "statement.json",
            "let.json",
            "arm.json",
            "arm-body.json",
            "short-arm.json",
            "cfg(test)",
        ] {
            assert!(!spells_it(&prod, stripped), "must strip {stripped}: {}", prod.spelling);
        }
        for kept in [
            "pub const KEPT_AFTER_ITEMS: &str = \"stays-after-items.json\";",
            "kept_field: u8,",
            "KeptVariant,",
            "pub fn real_code(given: &str) -> &str {",
            "let _ = \"stays-in-body.json\";",
            "match given {",
            "_ => \"stays-in-match.json\",",
        ] {
            assert!(writes(&prod, kept), "must keep {kept}: {}", prod.spelling);
        }
        let count = |brace: char| prod.code.iter().filter(|token| **token == Token::Punct(brace)).count();
        assert_eq!(count('{'), count('}'), "{}", prod.spelling);
    }

    #[test]
    fn sound_delegates_to_the_actions_and_keeps_the_monitor_for_external_changes() {
        let rule = rule_for("SoundSet");
        assert!(rule.actions.contains(&"SoundGet"));
        let mut fake = FakeRepo::new();
        let file = "apps/studio-settings/src/sound.rs";
        let source = r#"
            use crowbar_actions::{sound, pw_mon};
            fn audio() {
                sound::get();
                sound::set(args);
                pw_mon::watch_args();
                pw_mon::names_a_change(line);
            }
        "#;
        fake.write(file, source);
        assert_eq!(fake.check(rule), Vec::<String>::new());
        for call in [
            "sound::get",
            "sound::set",
            "pw_mon::watch_args",
            "pw_mon::names_a_change",
        ] {
            fake.write(file, &source.replace(call, "local"));
            let violations = fake.check(rule);
            assert_eq!(violations.len(), 1, "{violations:?}");
            assert!(violations[0].contains(call), "{violations:?}");
        }
        fake.write(file, source);
        for bypass in [
            "use crowbar_actions::wpctl as audio;",
            r#"fn run() { Command::new("wpctl"); }"#,
            r#"fn run() { command.arg("set-volume"); }"#,
            r#"fn run() { command.arg("set-mute"); }"#,
            r#"fn run() { command.arg("set-default"); }"#,
        ] {
            fake.write("apps/studio-settings/src/pages/sound.rs", bypass);
            assert_eq!(fake.check(rule).len(), 1, "{bypass}");
        }
    }

    #[test]
    fn bluetooth_delegates_to_the_actions_and_watches_bluez_without_calls_of_its_own() {
        let rule = rule_for("BluetoothPair");
        assert_eq!(rule.actions.len(), 7);
        let mut fake = FakeRepo::new();
        let file = "apps/studio-settings/src/bluetooth.rs";
        let source = r#"
            use crowbar_actions::bluetooth::{self, Discovery};
            use crowbar_actions::dbus_props::watch::ObjectWatcher;
            fn bluetooth() {
                bluetooth::get();
                bluetooth::set(args);
                Discovery::start();
                bluetooth::pair(args);
                bluetooth::connect(args);
                bluetooth::disconnect(args);
                bluetooth::remove(args);
                ObjectWatcher::spawn(name, changed);
            }
        "#;
        fake.write(file, source);
        assert_eq!(fake.check(rule), Vec::<String>::new());
        for (_, calls) in rule.required_calls {
            for call in *calls {
                let mut names = call.rsplitn(3, "::");
                let (function, module) = (names.next().unwrap(), names.next().unwrap());
                let written = format!("{module}::{function}(");
                assert!(source.contains(&written), "{written}");
                fake.write(file, &source.replace(&written, "local("));
                let violations = fake.check(rule);
                assert_eq!(violations.len(), 1, "{violations:?}");
                assert!(violations[0].contains(&written[..written.len() - 1]), "{violations:?}");
            }
        }
        fake.write(file, source);
        for bypass in [
            "fn run() { zbus::blocking::Connection::system(); }",
            "fn run() { fetch_managed_objects(conn, name); }",
            "fn run() { call(bluez::DEVICE_PAIR); }",
            "fn run() { call(bluez::ADAPTER_START_DISCOVERY); }",
            r#"fn run() { call("org.bluez.Adapter1"); }"#,
        ] {
            fake.write("apps/studio-settings/src/pages/bluetooth/action.rs", bypass);
            assert_eq!(fake.check(rule).len(), 1, "{bypass}");
        }
    }

    #[test]
    fn network_delegates_to_the_actions_and_makes_no_bus_call_of_its_own() {
        let rule = rule_for("NetworkConnect");
        assert_eq!(rule.actions.len(), 6);
        let mut fake = FakeRepo::new();
        let file = "apps/studio-settings/src/network.rs";
        let calls = ["get", "scan", "connect", "disconnect", "forget"].map(|act| format!("network::{act}(args);"));
        let source = format!(
            "use crowbar_actions::{{dbus_props::watch::ObjectWatcher, iwd, network}};\n\
             fn page() {{ {} ObjectWatcher::spawn(iwd::BUS_NAME, changed); }}\n",
            calls.join(" ")
        );
        fake.write(file, &source);
        assert_eq!(fake.check(rule), Vec::<String>::new());
        for call in calls.iter().map(String::as_str).chain(["ObjectWatcher::spawn"]) {
            fake.write(file, &source.replace(call, "local();"));
            let violations = fake.check(rule);
            assert_eq!(violations.len(), 1, "{call}: {violations:?}");
        }
        fake.write(file, &source);
        for bypass in [
            r#"fn run() { Proxy::new(bus, "net.connman.iwd", path, name); }"#,
            "fn run() { call(iwd::STATION_INTERFACE); }",
            "fn run() { call(iwd::KNOWN_NETWORK_INTERFACE); }",
            "fn run() { zbus::blocking::Connection::system(); }",
            "fn run() { fetch_managed_objects(bus, iwd::BUS_NAME); }",
            r#"const PROGRAM: &str = "ip";"#,
        ] {
            fake.write("apps/studio-settings/src/pages/network/action.rs", bypass);
            assert_eq!(fake.check(rule).len(), 1, "{bypass}");
        }
    }

    #[test]
    fn parity_checker_fails_when_input_or_power_page_writes_its_own_file_again() {
        let mut fake = FakeRepo::new();
        fake.write(
            "apps/studio-settings/src/main.rs",
            "use crowbar_actions::watch::{InputWatcher, PowerWatcher};\n",
        );
        fake.write("apps/software/src/main.rs", "fn main() {}\n");
        fake.write("apps/monitor/src/main.rs", "fn main() {}\n");
        fake.write("apps/shell/src/main.rs", "fn main() {}\n");

        fake.write(
            "apps/studio-settings/src/pages/input.rs",
            "use crowbar_actions::input;\npub fn rogue() { let _ = std::fs::write(\"input.json\", \"{}\"); }\n",
        );
        let input_rule = rule_for("InputSet");
        let input_violations = fake.check(input_rule);
        assert!(
            input_violations.iter().any(|v| v.contains("input.json")),
            "Input parity rule must fail when input.rs writes input.json: {input_violations:?}"
        );

        fake.write(
            "apps/studio-settings/src/pages/input.rs",
            "use crowbar_actions::input::InputPaths;\npub fn rogue(p: &InputPaths) { let _ = std::fs::write(p.input_path(), \"{}\"); }\n",
        );
        let input_accessor_violations = fake.check(input_rule);
        assert!(
            input_accessor_violations.iter().any(|v| v.contains("input_path(")),
            "Input parity rule must fail when input.rs writes via input_path(): {input_accessor_violations:?}"
        );

        fake.write(
            "apps/studio-settings/src/pages/power.rs",
            "use crowbar_actions::power;\npub fn rogue() { let _ = crowbar_fs::write_private_atomic(std::path::Path::new(\"power.json\"), b\"{}\"); }\n",
        );
        let power_rule = rule_for("PowerSet");
        let power_violations = fake.check(power_rule);
        assert!(
            power_violations.iter().any(|v| v.contains("power.json")),
            "Power parity rule must fail when power.rs writes power.json: {power_violations:?}"
        );

        fake.write(
            "apps/studio-settings/src/pages/power.rs",
            "use crowbar_actions::power::PowerPaths;\npub fn rogue(p: &PowerPaths) { let _ = crowbar_fs::write_private_atomic(&p.power_path(), b\"{}\"); }\n",
        );
        let power_accessor_violations = fake.check(power_rule);
        assert!(
            power_accessor_violations.iter().any(|v| v.contains("power_path(")),
            "Power parity rule must fail when power.rs writes via power_path(): {power_accessor_violations:?}"
        );

        fake.write(
            "apps/studio-settings/src/pages/appearance.rs",
            "use crowbar_actions::appearance;\n",
        );
        fake.write(
            "apps/studio-settings/src/main.rs",
            "use crowbar_actions::watch::{AppearanceWatcher, InputWatcher, PowerWatcher};\n",
        );
        let appearance_rule = rule_for("AppearanceSet");
        for (rogue, token) in [
            (
                "pub fn rogue(store: &ThemeStore) { let _ = std::fs::write(store.active_path(), \"{}\"); }\n",
                "active_path(",
            ),
            (
                "pub fn rogue(store: &ThemeStore) { let _ = store.lock_appearance(); }\n",
                "lock_appearance(",
            ),
            (
                "pub fn rogue(writer: &mut AppearanceLock) { let _ = writer.stage_personalization(base, draft); }\n",
                "stage_personalization(",
            ),
            (
                "pub fn rogue(store: &ThemeStore) { let _ = std::fs::remove_dir_all(store.appearance_directory()); }\n",
                "appearance_directory(",
            ),
            (
                "pub fn rogue(d: &D) { let _ = std::fs::remove_file(d.join(\"active.json\")); }\n",
                "active.json",
            ),
            (
                "pub fn rogue(d: &D) { let _ = std::fs::write(d.join(crowbar_theme::store::ACTIVE_FILE_NAME), []); }\n",
                "ACTIVE_FILE_NAME",
            ),
        ] {
            fake.write("apps/monitor/src/main.rs", rogue);
            let wallpaper_violations = fake.check(appearance_rule);
            assert!(
                wallpaper_violations
                    .iter()
                    .any(|v| v.contains("apps/monitor/src/main.rs") && v.contains(token)),
                "Appearance parity rule must fail when Monitor says {token}: {wallpaper_violations:?}"
            );
        }
    }

    #[test]
    fn parity_checker_fails_when_software_runs_xbps_query_for_search_or_details() {
        let mut fake = FakeRepo::new();
        fake.write("apps/software/src/main.rs", "fn main() {}\n");
        fake.write("apps/software/src/workflow.rs", "pub struct Workflow;\n");
        fake.write(
            "apps/software/src/transactions.rs",
            "use crowbar_actions::software;\n\
             pub fn ok() { let _ = (software::search, software::show, software::install_at, software::remove_at, software::update_at); }\n\
             pub fn rogue() { let _ = std::process::Command::new(\"/usr/bin/xbps-query\").args([\"-Rs\", \"tree\"]); }\n",
        );

        let rule = rule_for("SoftwareSearch");
        let violations = fake.check(rule);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("apps/software/src/transactions.rs") && v.contains("xbps-query")),
            "Software parity rule must fail on xbps-query in transactions.rs: {violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("apps/software/src/transactions.rs") && v.contains("\"-Rs\"")),
            "Software parity rule must fail on \"-Rs\": {violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|v| v
                    .contains("must delegate through crowbar-actions (missing 'crowbar_actions::software::search')")),
            "a function named and not called is no call: {violations:?}"
        );
    }

    #[test]
    fn parity_checker_fails_when_the_packages_inventory_file_runs_any_query_but_the_inventory() {
        let mut fake = FakeRepo::new();
        let source = "apps/software/src";
        fake.write(&format!("{source}/main.rs"), "fn main() {}\n");
        fake.write(&format!("{source}/workflow.rs"), "pub struct Workflow;\n");
        fake.write(
            &format!("{source}/transactions.rs"),
            "use crowbar_actions::software;\n\
             pub fn ok() { let _ = (software::search(), software::show(), software::install_at(), software::remove_at(), software::update_at()); }\n",
        );
        let inventory = "use crowbar_actions::software::InventoryQuery;\n\
                         fn answer(query: InventoryQuery) -> Vec<u8> { query.command().output().unwrap().stdout }\n\
                         pub fn installed() -> (Vec<u8>, Vec<u8>) { (answer(InventoryQuery::Installed), answer(InventoryQuery::InstalledByHand)) }\n\
                         pub fn name(id: &str) -> Option<&str> { id.rsplit_once('-').map(|(name, _)| name) }\n\
                         pub const TITLE: &str = \"Software \u{2014} Packages\";\n\
                         #[cfg(test)]\nmod tests { const FLAGS: &[&str] = &[\"-R\", \"-s\"]; fn stand_in() { let _ = std::process::Command::new(\"xbps-query\"); } }\n";
        let rule = rule_for("SoftwareSearch");

        fake.write(&format!("{source}/lib.rs"), inventory);
        assert_eq!(fake.unexcused(rule), Vec::<String>::new());
        let excused = fake.check(rule);
        assert_eq!(excused.len(), 1, "{excused:?}");
        assert!(
            excused[0].contains("apps/software/src/lib.rs") && excused[0].contains("'InventoryQuery'"),
            "{excused:?}"
        );

        for (rogue, found) in [
            (
                "pub fn search(term: &str) { let _ = std::process::Command::new(\"xbps-query\").args([\"-R\", \"-s\", term]).output(); }\n",
                &[
                    "token 'xbps-query'",
                    "token 'Command::new('",
                    "option '-R'",
                    "option '-s'",
                ][..],
            ),
            (
                "pub fn search(term: &str) { let _ = std::process::Command::new(crowbar_actions::software::XBPS_QUERY_NAME).args([\"--repository\", \"--search\", term]).output(); }\n",
                &[
                    "token 'XBPS_QUERY_NAME'",
                    "token 'Command::new('",
                    "option '--repository'",
                    "option '--search'",
                ][..],
            ),
            (
                "pub fn show(name: &str) { let _ = std::process::Command::new(crowbar_actions::software::DEFAULT_XBPS_QUERY).arg(name).output(); }\n",
                &["token 'DEFAULT_XBPS_QUERY'", "token 'Command::new('"][..],
            ),
            (
                "pub fn show(name: &str) { let _ = std::process::Command :: new(crowbar_actions::software::xbps_query_path()).arg(name).output(); }\n",
                &["token 'xbps_query_path'", "token 'Command::new('"][..],
            ),
            (
                "pub fn said() -> String { format!(\"{XBPS_QUERY_NAME} -S\") }\n",
                &["token 'XBPS_QUERY_NAME'"][..],
            ),
            (
                "pub fn search() -> Vec<u8> { InventoryQuery::Installed.command().arg(r\"-Rs\").output().unwrap().stdout }\n",
                &["option '-Rs'", "token '\"-Rs\"'"][..],
            ),
            (
                "pub fn show() -> Vec<u8> { InventoryQuery::Installed.command().arg(\"-S\").output().unwrap().stdout }\n",
                &["option '-S'"][..],
            ),
            (
                "pub fn listed() -> Vec<u8> { InventoryQuery::InstalledByHand.command().arg(\"-l\").output().unwrap().stdout }\n",
                &["option '-l'"][..],
            ),
        ] {
            fake.write(&format!("{source}/lib.rs"), &format!("{inventory}{rogue}"));
            let violations = fake.unexcused(rule);
            assert_eq!(violations.len(), found.len(), "{rogue}: {violations:?}");
            for found in found {
                assert!(
                    violations
                        .iter()
                        .any(|v| v.contains("apps/software/src/lib.rs") && v.contains(found)),
                    "the Packages rule must fail on {found} when lib.rs holds {rogue}: {violations:?}"
                );
            }
        }

        fake.write(&format!("{source}/lib.rs"), inventory);
        fake.write(
            &format!("{source}/workflow.rs"),
            "pub fn show(name: &str) { let _ = std::process::Command::new(crowbar_actions::software::XBPS_QUERY_NAME).arg(name).output(); }\n",
        );
        let violations = fake.unexcused(rule);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(
            violations[0].contains("apps/software/src/workflow.rs") && violations[0].contains("'XBPS_QUERY_NAME'"),
            "{violations:?}"
        );
        fake.write(&format!("{source}/workflow.rs"), "pub struct Workflow;\n");

        fake.write(&format!("{source}/lib.rs"), "pub fn installed() {}\n");
        fake.write(&format!("{source}/inventory.rs"), inventory);
        let violations = fake.unexcused(rule);
        assert_eq!(violations.len(), 3, "{violations:?}");
        for missing in [
            "'crowbar_actions::software::InventoryQuery::Installed'",
            "'crowbar_actions::software::InventoryQuery::InstalledByHand'",
        ] {
            assert!(
                violations
                    .iter()
                    .any(|v| v.contains("apps/software/src/lib.rs must delegate") && v.contains(missing)),
                "{violations:?}"
            );
        }
        assert!(
            violations
                .iter()
                .any(|v| v.contains("apps/software/src/inventory.rs") && v.contains("'InventoryQuery'")),
            "{violations:?}"
        );
    }

    #[test]
    fn the_sources_a_rule_reads_are_those_of_the_crate_that_holds_each_path() {
        for (path, root) in [
            ("apps/shell/src", "apps/shell/src"),
            ("apps/studio-settings/src/storage.rs", "apps/studio-settings/src"),
            ("base/launcher/src/quick_controls.rs", "base/launcher/src"),
            ("apps/shell/src/compositor/src/deep.rs", "apps/shell/src"),
            ("apps/shell/srcs/main.rs", "apps/shell/srcs/main.rs"),
            ("lab/void", "lab/void"),
        ] {
            assert_eq!(source_root(path), root, "{path}");
        }
    }
}
