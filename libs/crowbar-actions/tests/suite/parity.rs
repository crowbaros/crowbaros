// SPDX-License-Identifier: MIT
//! Repository-wide parity test (Milestone 4 spec #548, Testing Decision 3; ADR 0049).
//!
//! Fails when an app, the shell, or Base's launcher writes a setting or runs a
//! system command with code of its own where an OS action, or a function of
//! an action's module, exists in `crowbar-actions`. The apps are the `apps/*`
//! members of the root workspace, read from its manifest, so a new app is
//! covered from the day it joins ([`desktop_surfaces`]).
//!
//! ## Extending this test for a new slice (#580-#584, Software, Monitor, shell)
//!
//! Add one [`ParityRule`] entry to [`COVERED_SURFACES`] naming:
//! 1. `surface`: the page or app covered;
//! 2. `actions`: the [`ActionId`] variants covering it;
//! 3. `required_calls`: the production file(s) that must call `crowbar_actions`;
//! 4. `forbidden_writes`: `(scan, forbidden_tokens)` pairs catching direct file
//!    writes, bridge ops, or shell commands in production Rust source
//!    (non-`#[cfg(test)]`), across every desktop surface or in named paths;
//! 5. `forbidden_files`: deleted legacy modules that must not reappear;
//! 6. `only_options`: a file that still runs a command itself, and the only
//!    command-line options its production source may spell.
//!
//! [`every_action_id_is_covered_by_a_parity_rule`] enforces that every variant
//! in [`ActionId::ALL`] appears in [`COVERED_SURFACES`].
//!
//! A bypass that stays for now is an [`Exception`] in [`EXCEPTIONS`], which
//! names the app, the rule, the file, the token, and what the file does itself.
//! [`every_exception_still_excuses_a_bypass`] fails once the bypass is gone.

use crowbar_actions::ActionId;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// One surface (a Studio Settings page, Software, Monitor, or the shell) whose
/// settings or system acts are covered by `crowbar-actions`.
struct ParityRule {
    /// Human-readable name of the covered page or app.
    surface: &'static str,
    /// `crowbar-actions` action IDs that cover this surface.
    actions: &'static [ActionId],
    /// `(repo_relative_file, required_substrings)` proving the surface delegates
    /// to `crowbar-actions` in production code.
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

/// The `src` directory of every `apps/*` member of the workspace at `root`,
/// as its manifest lists them, and of Base's launcher.
fn desktop_surfaces(root: &Path) -> Vec<String> {
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("read the workspace manifest");
    let manifest: toml::Table = toml::from_str(&manifest).expect("parse the workspace manifest");
    let members = manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(toml::Value::as_array)
        .expect("the workspace manifest lists its members");
    let mut surfaces: Vec<String> = members
        .iter()
        .map(|member| member.as_str().expect("a workspace member is a path"))
        .filter(|member| member.starts_with("apps/"))
        .map(|member| format!("{member}/src"))
        .collect();
    assert!(!surfaces.is_empty(), "the workspace manifest lists no apps/* member");
    surfaces.push(LAUNCHER_SOURCE.to_string());
    surfaces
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
const EXCEPTIONS: &[Exception] = &[
    Exception {
        surface: "Lever Settings",
        rule: "Software — Vendor apps",
        file: "apps/lever-settings/src/gallery.rs",
        token: "/usr/share/crowbaros/recipes",
        bypasses: "Its gallery's fixture spells a shipped recipe's path as `vendor-apps show` reports it, and reads no recipe.",
    },
    Exception {
        surface: "Viewer",
        rule: "Studio Settings — Appearance",
        file: "apps/viewer/src/wallpaper.rs",
        token: "wallpaper::FILE_NAME",
        bypasses: "It saves the image the person is viewing as the custom wallpaper, and removes it, with a writer of its own. No action sets a wallpaper from an image, and `apply_theme`'s writer differs: it refuses a symbolic link in any folder above the file where Viewer checks two, makes a missing folder private, ignores a folder that cannot be synced, and words each refusal another way.",
    },
    Exception {
        surface: "Base's launcher",
        rule: "Studio Settings — Appearance",
        file: "base/launcher/src/person_state.rs",
        token: "wallpaper::FILE_NAME",
        bypasses: "It reads the custom wallpaper for the shell, and writes nothing.",
    },
    Exception {
        surface: "Packages",
        rule: "Software — Packages",
        file: "apps/software/src/lib.rs",
        token: "xbps-query",
        bypasses: "It lists the installed packages, and the ones installed by hand, with `xbps-query -l` and `xbps-query -m`. No action lists what is installed. The rule lets the file spell those two options and no other.",
    },
    Exception {
        surface: "Base's launcher",
        rule: "Launcher entries",
        file: "base/launcher/src/entries/mod.rs",
        token: "[Desktop Entry]",
        bypasses: "It decides which of the person's entries it lists for the shell, and finds the icon each of the system's names, with a reader of its own. `parse_desktop_entry_with` answers otherwise: it leaves out an entry whose `OnlyShowIn` lacks CrowbarOS or whose `NotShowIn` names it, takes the entry's name from `Name` in the reader's locale, which the launcher is not told, and gives no `Icon` for an entry it leaves out.",
    },
    Exception {
        surface: "Studio Settings",
        rule: "Launcher entries",
        file: "apps/studio-settings/src/default_apps.rs",
        token: "[Desktop Entry]",
        bypasses: "Its Default Apps page finds the apps that may open a kind of file with a reader of its own. `parse_desktop_entry_with` answers otherwise: it leaves out an entry by its `Type`, `TryExec`, `Exec`, `OnlyShowIn`, and `NotShowIn`, which the page does not read, gives no `Categories`, and counts the last of a repeated key where the page keeps the first `Name` and every `MimeType`. The page takes `Hidden` and `NoDisplay` in any case and from any line, names an entry with no `Name` by its ID, and stays in the main group past a line that opens a bracket and never closes it.",
    },
];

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
///
/// Each later settings or app slice (#580 displays, #581 default apps,
/// #582 sound, #583 network, #584 Bluetooth, #585-#589 apps/windows/services/
/// software) appends its entry here.
const COVERED_SURFACES: &[ParityRule] = &[
    ParityRule {
        surface: "Studio Settings — Appearance",
        actions: &[ActionId::AppearanceGet, ActionId::AppearanceSet],
        required_calls: &[
            (
                "apps/studio-settings/src/pages/appearance.rs",
                &["crowbar_actions::appearance"],
            ),
            ("apps/studio-settings/src/main.rs", &["AppearanceWatcher"]),
        ],
        forbidden_writes: &[
            (
                Scan::EveryDesktopSurface,
                &[
                    "appearance_path(",
                    "AppearancePaths::appearance_path",
                    "custom_wallpaper_path(",
                    "AppearancePaths::custom_wallpaper_path",
                    "wallpaper.rgba",
                    "wallpaper::FILE_NAME",
                ],
            ),
            (
                Scan::Only(&["apps/studio-settings/src"]),
                &[
                    "appearance.json",
                    "appearance.lock",
                    "current-theme.json",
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
        surface: "Studio Settings — Input",
        actions: &[ActionId::InputGet, ActionId::InputSet],
        required_calls: &[
            ("apps/studio-settings/src/pages/input.rs", &["crowbar_actions::input"]),
            ("apps/studio-settings/src/main.rs", &["InputWatcher"]),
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
        surface: "Studio Settings — Power",
        actions: &[ActionId::PowerGet, ActionId::PowerSet],
        required_calls: &[
            ("apps/studio-settings/src/pages/power.rs", &["crowbar_actions::power"]),
            ("apps/studio-settings/src/main.rs", &["PowerWatcher"]),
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
        surface: "The shell's launcher",
        actions: &[ActionId::AppsList, ActionId::AppsStart],
        required_calls: &[
            ("apps/shell/src/catalog.rs", &["crowbar_actions::apps"]),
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
        actions: &[ActionId::SnapshotsList],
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
        actions: &[ActionId::SnapshotsCreate, ActionId::SnapshotsRestore],
        required_calls: &[(
            "apps/studio-settings/src/storage.rs",
            &[
                "crowbar_actions::snapshots::create(",
                "crowbar_actions::snapshots::restore(",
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
        actions: &[ActionId::PowerRestart, ActionId::PowerOff, ActionId::PowerSleep],
        // Quick Settings delegates via Base's launcher so the shell stays off the root helper socket.
        required_calls: &[(
            "base/launcher/src/quick_controls.rs",
            &["crowbar_actions::power::run_act("],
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
            ActionId::SoftwareSearch,
            ActionId::SoftwareShow,
            ActionId::SoftwareInstall,
            ActionId::SoftwareRemove,
            ActionId::SoftwareUpdate,
        ],
        required_calls: &[(
            "apps/software/src/transactions.rs",
            &[
                "use crowbar_actions::",
                "software::search(",
                "software::show(",
                "software::install_at(",
                "software::remove_at(",
                "software::update_at(",
            ],
        )],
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
            (Scan::Only(&["apps/software/src"]), &["xbps-query"]),
        ],
        forbidden_files: &[],
        only_options: &[("apps/software/src/lib.rs", &["-l", "-m"])],
    },
    ParityRule {
        surface: "Software — Vendor apps",
        actions: &[
            ActionId::VendorAppsList,
            ActionId::VendorAppsShow,
            ActionId::VendorAppsSave,
            ActionId::VendorAppsInstall,
            ActionId::VendorAppsRemove,
            ActionId::VendorAppsUpdate,
        ],
        required_calls: &[(
            "apps/software/src/transactions.rs",
            &[
                "vendor_apps::list(",
                "vendor_apps::show(",
                "vendor_apps::install_at(",
                "vendor_apps::update_at(",
                "vendor_apps::remove_at(",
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
            ActionId::ServicesList,
            ActionId::ServicesShow,
            ActionId::ServicesStart,
            ActionId::ServicesStop,
            ActionId::ServicesRestart,
        ],
        required_calls: &[(
            "apps/monitor/src/services.rs",
            &[
                "crowbar_actions::services::list(",
                "crowbar_actions::services::run_act_at(",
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
        surface: "The shell's theme switcher",
        actions: &[],
        required_calls: &[(
            "base/launcher/src/person_state.rs",
            &[
                "crowbar_actions::appearance::apply_theme(",
                "crowbar_actions::appearance::cycle_background(",
            ],
        )],
        forbidden_writes: &[],
        forbidden_files: &[],
        only_options: &[],
    },
    ParityRule {
        surface: "Windows and workspaces",
        actions: &[
            ActionId::WindowsList,
            ActionId::WorkspacesShow,
            ActionId::WindowsMove,
            ActionId::WindowsFocus,
            ActionId::WindowsClose,
        ],
        // ADR 0057 keeps the shell on its own control channel (`required_calls: &[]`), only banning direct protocol clients.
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

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve repository root")
}

/// Every Rust file at or under `path` that holds production code: every one
/// but those that are test code alone ([`Declarations::is_test_only`]).
fn collect_rs_files(path: &Path, out: &mut Vec<PathBuf>) {
    collect_production_files(path, &mut Declarations::default(), out);
}

fn collect_production_files(path: &Path, declarations: &mut Declarations, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        if path.extension().and_then(|s| s.to_str()) == Some("rs") && !declarations.is_test_only(path) {
            out.push(path.to_path_buf());
        }
        return;
    }
    if !path.is_dir() {
        return;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(path)
        .unwrap_or_else(|e| panic!("read directory {}: {e}", path.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for entry in entries {
        collect_production_files(&entry, declarations, out);
    }
}

/// What the files of one scan say of the modules they declare, each file read
/// once.
#[derive(Default)]
struct Declarations {
    /// A file's code with its test code, and its production code alone, both
    /// without comments or the text of string literals. `None` for a file
    /// that cannot be read.
    code: HashMap<PathBuf, Option<(String, String)>>,
    test_only: HashMap<PathBuf, bool>,
}

impl Declarations {
    /// Whether `file` is test code alone: the `mod` that declares it is under
    /// `#[cfg(test)]`, or is in a file that is itself test code alone. The
    /// declaration is looked for where Rust looks for the file's parent
    /// module: `mod.rs`, `lib.rs`, and `main.rs` beside it, and the file
    /// named after its directory. A file no `mod` declares is production
    /// code.
    fn is_test_only(&mut self, file: &Path) -> bool {
        if let Some(known) = self.test_only.get(file) {
            return *known;
        }
        let test_only = self.declared_under_cfg_test_alone(file);
        self.test_only.insert(file.to_path_buf(), test_only);
        test_only
    }

    fn declared_under_cfg_test_alone(&mut self, file: &Path) -> bool {
        let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
            return false;
        };
        let Some(beside) = file.parent() else {
            return false;
        };
        let (dir, name) = match stem {
            "lib" | "main" => return false,
            "mod" => match (beside.parent(), beside.file_name().and_then(|s| s.to_str())) {
                (Some(dir), Some(name)) => (dir, name),
                _ => return false,
            },
            stem => (beside, stem),
        };
        let mut declared = false;
        for parent in [
            dir.join("mod.rs"),
            dir.join("lib.rs"),
            dir.join("main.rs"),
            dir.with_extension("rs"),
        ] {
            let (anywhere, in_production) = self.declares(&parent, name);
            if !anywhere {
                continue;
            }
            declared = true;
            if in_production && !self.is_test_only(&parent) {
                return false;
            }
        }
        declared
    }

    /// Whether `parent` declares the module `name` in a file of its own at
    /// all, and whether it does in its production code.
    fn declares(&mut self, parent: &Path, name: &str) -> (bool, bool) {
        let code = self.code.entry(parent.to_path_buf()).or_insert_with(|| {
            let source = fs::read_to_string(parent).ok()?;
            Some((
                without_string_literals(&without_comments(&source)),
                without_string_literals(&production_source(&source)),
            ))
        });
        match code {
            Some((whole, production)) => (declares_module(whole, name), declares_module(production, name)),
            None => (false, false),
        }
    }
}

/// Whether `code`, with its comments and the text of its string literals
/// taken out, declares the module `name` in a file of its own: `mod name;`.
fn declares_module(code: &str, name: &str) -> bool {
    code.match_indices("mod").any(|(at, _)| {
        let starts_a_word = !code[..at]
            .chars()
            .next_back()
            .is_some_and(|before| before.is_alphanumeric() || before == '_');
        let after = &code[at + "mod".len()..];
        starts_a_word
            && after.starts_with(char::is_whitespace)
            && after
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|rest| rest.trim_start().starts_with(';'))
    })
}

/// Checks if `bytes[i..]` starts a Rust raw string (`r"..."`, `r#"..."#`, `br#"..."#`)
/// and returns `(opening_quote_index, hash_count)` if so.
fn raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let mut j = i;
    if bytes.get(j) == Some(&b'b') {
        j += 1;
    }
    if bytes.get(j) != Some(&b'r') {
        return None;
    }
    // Ensure not the middle of an identifier (e.g. `foo_r#type` or `bar"`).
    if i > 0 {
        let prev = bytes[i - 1];
        if prev.is_ascii_alphanumeric() || prev == b'_' {
            return None;
        }
    }
    j += 1;
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) == Some(&b'"') {
        Some((j, hashes))
    } else {
        None
    }
}

/// Advances past a raw string starting at `quote_idx` with `hashes` closing `#`s.
fn skip_raw_string(bytes: &[u8], quote_idx: usize, hashes: usize) -> usize {
    let mut k = quote_idx + 1;
    while k < bytes.len() {
        if bytes[k] == b'"' {
            let mut matched = 0;
            while matched < hashes && k + 1 + matched < bytes.len() && bytes[k + 1 + matched] == b'#' {
                matched += 1;
            }
            if matched == hashes {
                return k + 1 + hashes;
            }
        }
        k += 1;
    }
    bytes.len()
}

/// Advances past a normal string starting at the opening `"` index.
fn skip_normal_string(bytes: &[u8], quote_idx: usize) -> usize {
    let mut k = quote_idx + 1;
    let mut escape = false;
    while k < bytes.len() {
        let b = bytes[k];
        if escape {
            escape = false;
        } else if b == b'\\' {
            escape = true;
        } else if b == b'"' {
            return k + 1;
        }
        k += 1;
    }
    bytes.len()
}

/// Advances past a nested Rust block comment starting at `/*`.
fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut k = start + 2;
    let mut depth = 1usize;
    while k + 1 < bytes.len() && depth > 0 {
        if bytes[k] == b'/' && bytes[k + 1] == b'*' {
            depth += 1;
            k += 2;
        } else if bytes[k] == b'*' && bytes[k + 1] == b'/' {
            depth -= 1;
            k += 2;
        } else {
            k += 1;
        }
    }
    k
}

/// The end of a character literal that starts at `start`, or `None` when the
/// `'` there starts a lifetime.
fn char_literal_end(source: &str, start: usize) -> Option<usize> {
    let rest = &source[start + 1..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\\' {
        let (_, escaped) = chars.next()?;
        let closes = if escaped == 'u' || escaped == 'x' {
            rest.find('\'')?
        } else {
            let (at, close) = chars.next()?;
            if close != '\'' {
                return None;
            }
            at
        };
        return Some(start + 1 + closes + 1);
    }
    if first == '\'' {
        return None;
    }
    let (at, close) = chars.next()?;
    (close == '\'').then_some(start + 1 + at + 1)
}

/// Where the item, field, arm, or statement an attribute is on ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// At its `;`: a `use`, a `static`, a `type`, a `let`, or a `const` that
    /// is no function.
    Semicolon,
    /// At its `;` or the `}` that closes its body: a `fn`, a `mod`, an
    /// `impl`, a type, or a macro.
    Body,
    /// At its `;`, the `}` that closes its body and a `,` straight after, or
    /// its `,`: a field, a variant, a match arm, or a statement.
    BodyOrComma,
}

/// How what starts at `head`, past its attributes and its visibility, ends.
fn ends_of(head: &str) -> Ends {
    let mut words = head
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty());
    match words.next() {
        Some("use" | "static" | "type" | "let") => Ends::Semicolon,
        Some("const") if !matches!(words.next(), Some("fn" | "unsafe" | "async" | "extern")) => Ends::Semicolon,
        Some(
            "const" | "fn" | "mod" | "impl" | "struct" | "enum" | "trait" | "union" | "unsafe" | "async" | "extern"
            | "macro_rules",
        ) => Ends::Body,
        _ => Ends::BodyOrComma,
    }
}

/// The index past the visibility that starts at `start`, as `pub` or
/// `pub(crate)`, or `start` when none does.
fn skip_visibility(source: &str, start: usize) -> usize {
    let Some(after) = source[start..].strip_prefix("pub") else {
        return start;
    };
    if after.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        return start;
    }
    let scope = after.trim_start();
    let past = if scope.starts_with('(') {
        scope.find(')').map_or(scope.len(), |close| close + 1)
    } else {
        0
    };
    source.len() - scope.len() + past
}

/// The end of what the attribute that ends at `start` is on: the item, field,
/// variant, match arm, or statement that follows it, with that one's other
/// attributes. Angle brackets are not followed, so a field whose type has a
/// `,` between them ends at that `,`.
fn skip_attributed(source: &str, start: usize) -> usize {
    let bytes = source.as_bytes();
    let mut k = start;
    loop {
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        if source[k..].starts_with("//") {
            while k < bytes.len() && bytes[k] != b'\n' {
                k += 1;
            }
        } else if source[k..].starts_with("/*") {
            k = skip_block_comment(bytes, k);
        } else if source[k..].starts_with("#[") {
            let mut depth = 0usize;
            while k < bytes.len() {
                if let Some((quote, hashes)) = raw_string_start(bytes, k) {
                    k = skip_raw_string(bytes, quote, hashes);
                    continue;
                }
                if bytes[k] == b'"' {
                    k = skip_normal_string(bytes, k);
                    continue;
                }
                if bytes[k] == b'[' {
                    depth += 1;
                } else if bytes[k] == b']' {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                k += 1;
            }
        } else {
            break;
        }
    }
    k = skip_visibility(source, k);
    let head_end = source[k..]
        .find(['{', ';', '=', '(', '"'])
        .map_or(source.len(), |at| k + at);
    let ends = ends_of(&source[k..head_end]);
    let mut depth = 0usize;
    while k < bytes.len() {
        if source[k..].starts_with("//") {
            while k < bytes.len() && bytes[k] != b'\n' {
                k += 1;
            }
            continue;
        }
        if source[k..].starts_with("/*") {
            k = skip_block_comment(bytes, k);
            continue;
        }
        if let Some((quote, hashes)) = raw_string_start(bytes, k) {
            k = skip_raw_string(bytes, quote, hashes);
            continue;
        }
        if bytes[k] == b'"' {
            k = skip_normal_string(bytes, k);
            continue;
        }
        if bytes[k] == b'\''
            && let Some(end) = char_literal_end(source, k)
        {
            k = end;
            continue;
        }
        match bytes[k] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return k;
                }
                depth -= 1;
                if bytes[k] == b'}' && depth == 0 && ends != Ends::Semicolon {
                    let comma = ends == Ends::BodyOrComma && bytes.get(k + 1) == Some(&b',');
                    return k + 1 + usize::from(comma);
                }
            }
            b';' if depth == 0 => return k + 1,
            b',' if depth == 0 && ends == Ends::BodyOrComma => return k + 1,
            _ => {}
        }
        k += 1;
    }
    bytes.len()
}

/// A Rust source file with its comments taken out, and with everything under
/// `#[cfg(test)]` taken out too unless `keep_test_code`. String and character
/// literals stay as written, and a `"` in a character literal opens no
/// string.
fn stripped_source(source: &str, keep_test_code: bool) -> String {
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i = skip_block_comment(bytes, i);
            out.push(' ');
            continue;
        }
        if let Some((quote_idx, hashes)) = raw_string_start(bytes, i) {
            let end = skip_raw_string(bytes, quote_idx, hashes);
            out.push_str(&source[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'"' {
            let end = skip_normal_string(bytes, i);
            out.push_str(&source[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'\''
            && let Some(end) = char_literal_end(source, i)
        {
            out.push_str(&source[i..end]);
            i = end;
            continue;
        }
        if !keep_test_code && source[i..].starts_with("#[cfg(test)]") {
            i = skip_attributed(source, i + "#[cfg(test)]".len());
            out.push(' ');
            continue;
        }
        let ch = source[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// A Rust source file's production code: its comments are taken out, and so
/// is every item, field, variant, match arm, and statement under
/// `#[cfg(test)]`, whatever it is. String literals stay as written.
fn production_source(source: &str) -> String {
    stripped_source(source, false)
}

/// A Rust source file with its comments taken out and nothing else.
fn without_comments(source: &str) -> String {
    stripped_source(source, true)
}

/// What `rule` finds wrong in the repository at `root`: the violations no
/// exception can excuse, and each forbidden token it finds.
fn rule_findings(root: &Path, rule: &ParityRule) -> (Vec<String>, Vec<Bypass>) {
    let mut violations = Vec::new();
    let mut bypasses = Vec::new();
    let mut declarations = Declarations::default();

    for rel in rule.forbidden_files {
        let full = root.join(rel);
        if full.exists() {
            violations.push(format!(
                "[{}] legacy file still exists and must stay removed: {rel}",
                rule.surface
            ));
        }
    }

    for (rel, needles) in rule.required_calls {
        let full = root.join(rel);
        let Ok(content) = fs::read_to_string(&full) else {
            violations.push(format!("[{}] required source file missing: {rel}", rule.surface));
            continue;
        };
        let prod = production_source(&content);
        let code = without_string_literals(&prod);
        for needle in *needles {
            if !code.contains(needle) {
                violations.push(format!(
                    "[{}] {rel} must delegate through crowbar-actions (missing '{needle}')",
                    rule.surface
                ));
            }
        }
    }

    for (scan, forbidden_tokens) in rule.forbidden_writes {
        let scan_paths: Vec<String> = match scan {
            Scan::EveryDesktopSurface => desktop_surfaces(root),
            Scan::Only(paths) => paths.iter().map(ToString::to_string).collect(),
        };
        let mut files = Vec::new();
        for rel in &scan_paths {
            collect_production_files(&root.join(rel), &mut declarations, &mut files);
        }
        if files.is_empty() {
            violations.push(format!(
                "[{}] no Rust source files found under {:?}",
                rule.surface, scan_paths
            ));
            continue;
        }
        for path in files {
            let content = fs::read_to_string(&path).expect("read source file");
            let prod = production_source(&content);
            for needle in *forbidden_tokens {
                if prod.contains(needle) {
                    let display = path.strip_prefix(root).unwrap_or(&path);
                    bypasses.push(Bypass {
                        rule: rule.surface,
                        file: display.display().to_string(),
                        token: needle,
                    });
                }
            }
        }
    }

    for (rel, allowed) in rule.only_options {
        let Ok(content) = fs::read_to_string(root.join(rel)) else {
            continue;
        };
        let prod = production_source(&content);
        for option in string_literals(&prod) {
            if option.len() > 1 && option.starts_with('-') && !allowed.contains(&option) {
                violations.push(format!(
                    "[{}] {rel}: spells the command-line option '{option}', and may spell only {allowed:?}",
                    rule.surface
                ));
            }
        }
    }

    (violations, bypasses)
}

/// The text of every string literal in `source`, raw or not, as it is
/// spelled between its quotes.
/// `source` with the text of every string literal taken out, so that a call
/// named only inside a string is not a call.
fn without_string_literals(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    let mut rest = source;
    for literal in string_literals(source) {
        let start = literal.as_ptr() as usize - rest.as_ptr() as usize;
        code.push_str(&rest[..start]);
        rest = &rest[start + literal.len()..];
    }
    code.push_str(rest);
    code
}

fn string_literals(source: &str) -> Vec<&str> {
    let bytes = source.as_bytes();
    let mut literals = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(quote) = ["'\"'", "'\\\"'"]
            .iter()
            .find(|quote| bytes[i..].starts_with(quote.as_bytes()))
        {
            i += quote.len();
        } else if let Some((quote_idx, hashes)) = raw_string_start(bytes, i) {
            let end = skip_raw_string(bytes, quote_idx, hashes);
            let text = &source[quote_idx + 1..end];
            literals.push(text.strip_suffix(&format!("\"{}", "#".repeat(hashes))).unwrap_or(text));
            i = end;
        } else if bytes[i] == b'"' {
            let end = skip_normal_string(bytes, i);
            let text = &source[i + 1..end];
            literals.push(text.strip_suffix('"').unwrap_or(text));
            i = end;
        } else {
            i += 1;
        }
    }
    literals
}

/// Every violation of `rule` in the repository at `root` that no exception
/// excuses.
fn unexcused_violations(root: &Path, rule: &ParityRule) -> Vec<String> {
    let (mut violations, bypasses) = rule_findings(root, rule);
    violations.extend(
        bypasses
            .iter()
            .filter(|bypass| !EXCEPTIONS.iter().any(|exception| exception.excuses(bypass)))
            .map(ToString::to_string),
    );
    violations
}

/// Every violation of `rule` in the repository at `root`, with no exception
/// applied.
fn check_rule_against(root: &Path, rule: &ParityRule) -> Vec<String> {
    let (mut violations, bypasses) = rule_findings(root, rule);
    violations.extend(bypasses.iter().map(ToString::to_string));
    violations
}

/// The apps a fake repository's workspace manifest lists.
const FAKE_APPS: &[&str] = &["apps/studio-settings", "apps/software", "apps/monitor", "apps/shell"];

#[test]
fn a_call_named_only_inside_a_string_is_not_a_call() {
    let delegating = "fn list() { let _ = crowbar_actions::services::list(); }\n";
    let pretending = "fn list() -> &'static str { \"use crowbar_actions::services::list( to read services\" }\n";
    let raw = "fn list() -> &'static str { r#\"crowbar_actions::services::list(\"# }\n";
    let needle = "crowbar_actions::services::list(";
    assert!(without_string_literals(&production_source(delegating)).contains(needle));
    assert!(!without_string_literals(&production_source(pretending)).contains(needle));
    assert!(!without_string_literals(&production_source(raw)).contains(needle));
    assert_eq!(
        without_string_literals("let a = \"one\"; let b = \"two\";"),
        "let a = \"\"; let b = \"\";"
    );
}

#[test]
fn parity_checker_fails_when_an_app_or_the_launcher_speaks_to_another_desktop() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-desktop-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    let sources: Vec<PathBuf> = FAKE_APPS
        .iter()
        .map(|app| fake_root.join(app).join("src/main.rs"))
        .chain([fake_root.join(LAUNCHER_SOURCE).join("app.rs")])
        .collect();
    let native = "pub fn run() {}\n#[cfg(test)]\nmod tests { const ACT: &str = \"systemctl restart foo\"; }\n";
    for source in &sources {
        fs::write(source, native).unwrap();
    }
    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.surface == "The desktop is Fulcrum on Void")
        .unwrap();
    assert_eq!(check_rule_against(&fake_root, rule), Vec::<String>::new());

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
            fs::write(source, foreign).unwrap();
            let file = source.strip_prefix(&fake_root).unwrap().display().to_string();
            let violations = check_rule_against(&fake_root, rule);
            assert_eq!(violations.len(), 1, "{violations:?}");
            assert!(
                violations[0].contains(&file) && violations[0].contains(token),
                "the rule must fail when {file} names {token}: {violations:?}"
            );
            fs::write(source, native).unwrap();
        }
    }

    let adapter = fake_root.join("apps/shell/src/compositor/hyprland.rs");
    fs::create_dir_all(adapter.parent().unwrap()).unwrap();
    fs::write(&adapter, "pub fn run() {}\n").unwrap();
    let violations = check_rule_against(&fake_root, rule);
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(violations[0].contains("hyprland.rs"), "{violations:?}");

    let _ = fs::remove_dir_all(&fake_root);
}

/// Makes `root` a repository whose workspace lists [`FAKE_APPS`] and a
/// library, with an empty `src` directory for each app and the launcher.
fn write_fake_workspace(root: &Path) {
    fs::create_dir_all(root).unwrap();
    let members: Vec<String> = FAKE_APPS
        .iter()
        .chain(&["libs/crowbar-actions"])
        .map(|member| format!("\"{member}\""))
        .collect();
    fs::write(
        root.join("Cargo.toml"),
        format!("[workspace]\nmembers = [{}]\n", members.join(", ")),
    )
    .unwrap();
    for member in FAKE_APPS {
        fs::create_dir_all(root.join(member).join("src")).unwrap();
    }
    fs::create_dir_all(root.join(LAUNCHER_SOURCE)).unwrap();
}

#[test]
fn parity_checker_fails_when_a_surface_speaks_the_windows_protocol_itself() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-win-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    for app in FAKE_APPS {
        fs::write(fake_root.join(app).join("src/main.rs"), "fn main() {}\n").unwrap();
    }
    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.actions.contains(&ActionId::WindowsFocus))
        .unwrap();
    assert!(check_rule_against(&fake_root, rule).is_empty());

    fs::write(
        fake_root.join("apps/monitor/src/main.rs"),
        "use crowbar_actions::windows;\nfn main() { let _ = windows::list; }\n",
    )
    .unwrap();
    assert!(check_rule_against(&fake_root, rule).is_empty());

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
        fs::write(fake_root.join("apps/shell/src/main.rs"), rogue).unwrap();
        let violations = check_rule_against(&fake_root, rule);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("apps/shell/src/main.rs") && v.contains(token)),
            "the windows rule must fail when the shell says {token}: {violations:?}"
        );
    }

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn parity_checker_fails_when_an_app_or_the_launcher_reads_a_launcher_entry_itself() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-entries-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    let sources: Vec<PathBuf> = FAKE_APPS
        .iter()
        .map(|app| fake_root.join(app).join("src/main.rs"))
        .chain([fake_root.join(LAUNCHER_SOURCE).join("entries.rs")])
        .collect();
    let delegating = "pub fn listed(text: &str) -> bool { crowbar_actions::apps::parse_desktop_entry(String::new(), \"/a\".into(), text, \"en_US\").is_some() }\n\
                      #[cfg(test)]\nmod tests { const ENTRY: &str = \"[Desktop Entry]\\nName=A\\n\"; }\n";
    for source in &sources {
        fs::write(source, delegating).unwrap();
    }
    let reader = "pub fn in_main_group(line: &str) -> bool { line == \"[Desktop Entry]\" }\n";
    fs::create_dir_all(fake_root.join("libs/crowbar-actions/src")).unwrap();
    fs::write(fake_root.join("libs/crowbar-actions/src/apps.rs"), reader).unwrap();
    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.surface == "Launcher entries")
        .unwrap();
    assert_eq!(check_rule_against(&fake_root, rule), Vec::<String>::new());

    for source in &sources {
        fs::write(source, reader).unwrap();
        let file = source.strip_prefix(&fake_root).unwrap().display().to_string();
        let violations = check_rule_against(&fake_root, rule);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(
            violations[0].contains(&file) && violations[0].contains("[Desktop Entry]"),
            "the launcher entries rule must fail when {file} reads an entry itself: {violations:?}"
        );
        fs::write(source, delegating).unwrap();
    }

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn parity_checker_fails_when_the_launcher_stops_applying_a_theme_through_crowbar_actions() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-theme-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    let launcher = fake_root.join(LAUNCHER_SOURCE);
    let delegating = "pub fn apply(p: &P) { let _ = crowbar_actions::appearance::apply_theme(p, \"nord\", None); }\n\
                      pub fn cycle(p: &P) { let _ = crowbar_actions::appearance::cycle_background(p); }\n";
    fs::write(launcher.join("person_state.rs"), delegating).unwrap();
    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.surface == "The shell's theme switcher")
        .unwrap();
    assert_eq!(check_rule_against(&fake_root, rule), Vec::<String>::new());

    fs::write(launcher.join("person_state.rs"), "pub fn apply() {}\n").unwrap();
    let violations = check_rule_against(&fake_root, rule);
    assert!(
        violations
            .iter()
            .any(|v| v.contains("crowbar_actions::appearance::apply_theme(")),
        "the theme rule must fail when the launcher stops calling crowbar-actions: {violations:?}"
    );

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn every_action_id_is_covered_by_a_parity_rule() {
    let covered: HashSet<ActionId> = COVERED_SURFACES
        .iter()
        .flat_map(|rule| rule.actions.iter().copied())
        .collect();
    for id in ActionId::ALL {
        assert!(
            covered.contains(id),
            "Action {} {} ({id:?}) has no ParityRule in COVERED_SURFACES (libs/crowbar-actions/tests/suite/parity.rs)",
            id.thing(),
            id.act()
        );
    }
}

#[test]
fn desktop_surfaces_delegate_all_covered_settings_and_acts_to_crowbar_actions() {
    let root = repo_root();
    let violations: Vec<String> = COVERED_SURFACES
        .iter()
        .flat_map(|rule| unexcused_violations(&root, rule))
        .collect();
    assert!(
        violations.is_empty(),
        "Parity violations detected (ADR 0049 — surfaces must call crowbar-actions instead of writing settings or running commands with code of their own):\n{}",
        violations.join("\n")
    );
}

#[test]
fn a_test_module_in_a_file_of_its_own_is_not_scanned() {
    let root = std::env::temp_dir().join(format!("crowbar-parity-test-modules-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("state/tests")).unwrap();
    fs::write(root.join("state/mod.rs"), "fn real() {}\n#[cfg(test)]\nmod tests;\n").unwrap();
    fs::write(root.join("state/tests.rs"), "mod more;\nfn fixture() {}\n").unwrap();
    fs::write(root.join("state/tests/more.rs"), "fn fixture() {}\n").unwrap();
    let mut found = Vec::new();
    collect_rs_files(&root, &mut found);
    assert_eq!(found, vec![root.join("state/mod.rs")]);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_file_is_test_code_when_the_mod_that_declares_it_is_under_cfg_test_whatever_its_name() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-declared-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    for app in FAKE_APPS {
        fs::write(fake_root.join(app).join("src/main.rs"), "fn main() {}\n").unwrap();
    }
    let src = fake_root.join("apps/shell/src");
    fs::create_dir_all(src.join("agent/controller_tests")).unwrap();
    fs::create_dir_all(src.join("agent/controller")).unwrap();
    let rogue = "pub fn rogue(d: &D) { let _ = std::fs::write(d.join(crowbar_theme::wallpaper::FILE_NAME), []); }\n";
    let quiet = "pub fn quiet() {}\n";
    let main = "mod agent;\n#[cfg(test)]\nmod tree_tests;\nmod tests;\nfn main() {}\n";
    let agent = "// mod contract;\n\
        const NOTE: &str = \"mod contract; mod controller_tests;\";\n\
        #[cfg(test)]\nmod controller_tests;\n\
        mod controller;\n\
        #[cfg(test)]\n#[expect(dead_code, reason = \"a fixture\")]\npub(crate) mod contract;\n";
    fs::write(src.join("main.rs"), main).unwrap();
    fs::write(src.join("tests.rs"), quiet).unwrap();
    fs::write(src.join("tree_tests.rs"), rogue).unwrap();
    fs::write(src.join("agent/mod.rs"), agent).unwrap();
    fs::write(src.join("agent/contract.rs"), rogue).unwrap();
    fs::write(src.join("agent/controller_tests.rs"), format!("mod cases;\n{rogue}")).unwrap();
    fs::write(src.join("agent/controller_tests/cases.rs"), rogue).unwrap();
    fs::write(
        src.join("agent/controller.rs"),
        "#[cfg(test)]\nmod probe;\npub fn quiet() {}\n",
    )
    .unwrap();
    fs::write(src.join("agent/controller/probe.rs"), rogue).unwrap();
    fs::write(src.join("agent/undeclared.rs"), quiet).unwrap();

    let mut found = Vec::new();
    collect_rs_files(&src, &mut found);
    assert_eq!(
        found,
        [
            "agent/controller.rs",
            "agent/mod.rs",
            "agent/undeclared.rs",
            "main.rs",
            "tests.rs"
        ]
        .map(|file| src.join(file))
    );

    let wallpaper_rule = ParityRule {
        surface: "A rule over every desktop surface",
        actions: &[],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["wallpaper::FILE_NAME"])],
        forbidden_files: &[],
        only_options: &[],
    };
    assert_eq!(check_rule_against(&fake_root, &wallpaper_rule), Vec::<String>::new());

    for (file, declaring, production) in [
        ("tests.rs", "main.rs", main.to_string()),
        ("agent/undeclared.rs", "agent/mod.rs", agent.to_string()),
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
        let was = fs::read_to_string(src.join(file)).unwrap();
        let declared = fs::read_to_string(src.join(declaring)).unwrap();
        fs::write(src.join(file), rogue).unwrap();
        fs::write(src.join(declaring), production).unwrap();
        let violations = check_rule_against(&fake_root, &wallpaper_rule);
        assert!(
            violations
                .iter()
                .any(|v| v.contains(&format!("apps/shell/src/{file}:"))),
            "{file} is production code and must be scanned: {violations:?}"
        );
        fs::write(src.join(file), was).unwrap();
        fs::write(src.join(declaring), declared).unwrap();
    }
    assert_eq!(check_rule_against(&fake_root, &wallpaper_rule), Vec::<String>::new());

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn every_exception_still_excuses_a_bypass() {
    let root = repo_root();
    let bypasses: Vec<Bypass> = COVERED_SURFACES
        .iter()
        .flat_map(|rule| rule_findings(&root, rule).1)
        .collect();
    for exception in EXCEPTIONS {
        assert!(
            !exception.surface.is_empty() && !exception.bypasses.is_empty(),
            "the exception for {} must name its app and say what the file does itself",
            exception.file
        );
        assert!(
            bypasses.iter().any(|bypass| exception.excuses(bypass)),
            "{} no longer trips [{}] with '{}' in {} ({}): remove its exception from EXCEPTIONS",
            exception.surface,
            exception.rule,
            exception.token,
            exception.file,
            exception.bypasses
        );
    }
}

#[test]
fn every_app_the_workspace_lists_is_scanned_and_nothing_else() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    let listed = desktop_surfaces(&repo_root());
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

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-apps-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    for app in FAKE_APPS {
        fs::write(fake_root.join(app).join("src/main.rs"), "fn main() {}\n").unwrap();
    }
    let rogue = "pub fn rogue(d: &D) { let _ = std::fs::write(d.join(crowbar_theme::wallpaper::FILE_NAME), []); }\n";
    for unlisted in ["apps/new-app/src", "libs/crowbar-actions/src"] {
        fs::create_dir_all(fake_root.join(unlisted)).unwrap();
        fs::write(fake_root.join(unlisted).join("lib.rs"), rogue).unwrap();
    }
    let wallpaper_rule = ParityRule {
        surface: "A rule over every desktop surface",
        actions: &[],
        required_calls: &[],
        forbidden_writes: &[(Scan::EveryDesktopSurface, &["wallpaper::FILE_NAME"])],
        forbidden_files: &[],
        only_options: &[],
    };
    assert_eq!(check_rule_against(&fake_root, &wallpaper_rule), Vec::<String>::new());

    fs::write(
        fake_root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"apps/shell\", \"apps/new-app\", \"libs/crowbar-actions\"]\n",
    )
    .unwrap();
    let violations = check_rule_against(&fake_root, &wallpaper_rule);
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("apps/new-app/src/lib.rs") && violations[0].contains("wallpaper::FILE_NAME"),
        "{violations:?}"
    );

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn production_source_strips_cfg_test_modules_and_comments_but_keeps_production_strings() {
    let sample = r###"
// Comment mentioning "input.json" and "power.json" is ignored.
/* Block comment mentioning "appearance.json" /* nested */ is ignored. */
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
    let prod = production_source(sample);
    assert!(prod.contains("\"input.json\""), "must keep production string");
    assert!(
        prod.contains("configure_power // inside raw string"),
        "must keep raw string verbatim"
    );
    assert!(!prod.contains("appearance.json"), "must strip block comments");
    assert!(
        !prod.contains("\"power.json\""),
        "must strip #[cfg(test)] mod tests even with braces inside strings"
    );
}

#[test]
fn a_quote_in_a_character_literal_opens_no_string() {
    let sample = "pub fn bare<'a>(text: &'a str) -> &'a str { text.trim_matches('\"').trim_matches('\\'') }\n\
        #[cfg(test)]\nmod tests { const FILE: &str = \"power.json\"; }\n\
        pub const KEPT: &str = \"input.json\";\n";
    let prod = production_source(sample);
    assert!(!prod.contains("power.json"), "{prod}");
    assert!(prod.contains("text.trim_matches('\"').trim_matches('\\'')"), "{prod}");
    assert!(prod.contains("pub const KEPT: &str = \"input.json\";"), "{prod}");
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
    let prod = production_source(sample);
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
        assert!(!prod.contains(stripped), "must strip {stripped}: {prod}");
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
        assert!(prod.contains(kept), "must keep {kept}: {prod}");
    }
    assert_eq!(prod.matches('{').count(), prod.matches('}').count(), "{prod}");
}

#[test]
fn parity_checker_fails_when_input_or_power_page_writes_its_own_file_again() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-neg-{}-{stamp}-{id}", std::process::id()));

    write_fake_workspace(&fake_root);
    fs::create_dir_all(fake_root.join("apps/studio-settings/src/pages")).unwrap();
    fs::write(
        fake_root.join("apps/studio-settings/src/main.rs"),
        "use crowbar_actions::watch::{InputWatcher, PowerWatcher};\n",
    )
    .unwrap();
    fs::write(fake_root.join("apps/software/src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(fake_root.join("apps/monitor/src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(fake_root.join("apps/shell/src/main.rs"), "fn main() {}\n").unwrap();

    fs::write(
        fake_root.join("apps/studio-settings/src/pages/input.rs"),
        "use crowbar_actions::input;\npub fn rogue() { let _ = std::fs::write(\"input.json\", \"{}\"); }\n",
    )
    .unwrap();
    let input_rule = COVERED_SURFACES
        .iter()
        .find(|r| r.actions.contains(&ActionId::InputSet))
        .unwrap();
    let input_violations = check_rule_against(&fake_root, input_rule);
    assert!(
        input_violations.iter().any(|v| v.contains("input.json")),
        "Input parity rule must fail when input.rs writes input.json: {input_violations:?}"
    );

    fs::write(
        fake_root.join("apps/studio-settings/src/pages/input.rs"),
        "use crowbar_actions::input::InputPaths;\npub fn rogue(p: &InputPaths) { let _ = std::fs::write(p.input_path(), \"{}\"); }\n",
    )
    .unwrap();
    let input_accessor_violations = check_rule_against(&fake_root, input_rule);
    assert!(
        input_accessor_violations.iter().any(|v| v.contains("input_path(")),
        "Input parity rule must fail when input.rs writes via input_path(): {input_accessor_violations:?}"
    );

    fs::write(
        fake_root.join("apps/studio-settings/src/pages/power.rs"),
        "use crowbar_actions::power;\npub fn rogue() { let _ = crowbar_fs::write_private_atomic(std::path::Path::new(\"power.json\"), b\"{}\"); }\n",
    )
    .unwrap();
    let power_rule = COVERED_SURFACES
        .iter()
        .find(|r| r.actions.contains(&ActionId::PowerSet))
        .unwrap();
    let power_violations = check_rule_against(&fake_root, power_rule);
    assert!(
        power_violations.iter().any(|v| v.contains("power.json")),
        "Power parity rule must fail when power.rs writes power.json: {power_violations:?}"
    );

    fs::write(
        fake_root.join("apps/studio-settings/src/pages/power.rs"),
        "use crowbar_actions::power::PowerPaths;\npub fn rogue(p: &PowerPaths) { let _ = crowbar_fs::write_private_atomic(&p.power_path(), b\"{}\"); }\n",
    )
    .unwrap();
    let power_accessor_violations = check_rule_against(&fake_root, power_rule);
    assert!(
        power_accessor_violations.iter().any(|v| v.contains("power_path(")),
        "Power parity rule must fail when power.rs writes via power_path(): {power_accessor_violations:?}"
    );

    fs::write(
        fake_root.join("apps/studio-settings/src/pages/appearance.rs"),
        "use crowbar_actions::appearance;\n",
    )
    .unwrap();
    fs::write(
        fake_root.join("apps/studio-settings/src/main.rs"),
        "use crowbar_actions::watch::{AppearanceWatcher, InputWatcher, PowerWatcher};\n",
    )
    .unwrap();
    fs::write(
        fake_root.join("apps/monitor/src/main.rs"),
        "use crowbar_actions::appearance::AppearancePaths;\npub fn rogue(p: &AppearancePaths) { let _ = std::fs::write(p.appearance_path(), \"{}\"); }\n",
    )
    .unwrap();
    let appearance_rule = COVERED_SURFACES
        .iter()
        .find(|r| r.actions.contains(&ActionId::AppearanceSet))
        .unwrap();
    let monitor_violations = check_rule_against(&fake_root, appearance_rule);
    assert!(
        monitor_violations
            .iter()
            .any(|v| v.contains("apps/monitor/src/main.rs") && v.contains("appearance_path(")),
        "Appearance parity rule must fail when Monitor writes via appearance_path(): {monitor_violations:?}"
    );

    for (rogue, token) in [
        (
            "use crowbar_theme::wallpaper;\npub fn rogue(d: &D) { let _ = std::fs::write(d.join(wallpaper::FILE_NAME), []); }\n",
            "wallpaper::FILE_NAME",
        ),
        (
            "pub fn rogue(d: &D) { let _ = std::fs::remove_file(d.join(\"wallpaper.rgba\")); }\n",
            "wallpaper.rgba",
        ),
    ] {
        fs::write(fake_root.join("apps/monitor/src/main.rs"), rogue).unwrap();
        let wallpaper_violations = check_rule_against(&fake_root, appearance_rule);
        assert!(
            wallpaper_violations
                .iter()
                .any(|v| v.contains("apps/monitor/src/main.rs") && v.contains(token)),
            "Appearance parity rule must fail when Monitor says {token}: {wallpaper_violations:?}"
        );
    }

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn parity_checker_fails_when_software_runs_xbps_query_for_search_or_details() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-sw-{}-{stamp}-{id}", std::process::id()));

    fs::create_dir_all(fake_root.join("apps/software/src")).unwrap();
    fs::write(fake_root.join("apps/software/src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        fake_root.join("apps/software/src/workflow.rs"),
        "pub struct Workflow;\n",
    )
    .unwrap();
    fs::write(
        fake_root.join("apps/software/src/transactions.rs"),
        "use crowbar_actions::software;\n\
         pub fn ok() { let _ = (software::search, software::show, software::install_at, software::remove_at, software::update_at); }\n\
         pub fn rogue() { let _ = std::process::Command::new(\"/usr/bin/xbps-query\").args([\"-Rs\", \"tree\"]); }\n",
    )
    .unwrap();

    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.actions.contains(&ActionId::SoftwareSearch))
        .unwrap();
    let violations = check_rule_against(&fake_root, rule);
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

    let _ = fs::remove_dir_all(&fake_root);
}

#[test]
fn parity_checker_fails_when_the_packages_inventory_file_runs_any_query_but_the_inventory() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-inventory-{}-{stamp}-{id}", std::process::id()));
    write_fake_workspace(&fake_root);
    let source = fake_root.join("apps/software/src");
    fs::write(source.join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(source.join("workflow.rs"), "pub struct Workflow;\n").unwrap();
    fs::write(
        source.join("transactions.rs"),
        "use crowbar_actions::software;\n\
         pub fn ok() { let _ = (software::search(), software::show(), software::install_at(), software::remove_at(), software::update_at()); }\n",
    )
    .unwrap();
    let inventory = "use std::process::Command;\n\
                     fn query(flag: &str) -> Vec<u8> { Command::new(\"xbps-query\").arg(flag).output().unwrap().stdout }\n\
                     pub fn installed() -> (Vec<u8>, Vec<u8>) { (query(\"-l\"), query(\"-m\")) }\n\
                     pub fn name(id: &str) -> Option<&str> { id.rsplit_once('-').map(|(name, _)| name) }\n\
                     pub const TITLE: &str = \"Software \u{2014} Packages\";\n\
                     #[cfg(test)]\nmod tests { const FLAGS: &[&str] = &[\"-R\", \"-s\"]; }\n";
    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.actions.contains(&ActionId::SoftwareSearch))
        .unwrap();

    fs::write(source.join("lib.rs"), inventory).unwrap();
    assert_eq!(unexcused_violations(&fake_root, rule), Vec::<String>::new());

    for (rogue, options) in [
        (
            "pub fn search(term: &str) { let _ = Command::new(\"xbps-query\").args([\"-R\", \"-s\", term]).output(); }\n",
            &["'-R'", "'-s'"][..],
        ),
        (
            "pub fn search(term: &str) { let _ = Command::new(\"xbps-query\").args([\"--repository\", \"--search\", term]).output(); }\n",
            &["'--repository'", "'--search'"][..],
        ),
        ("pub fn search() -> Vec<u8> { query(r\"-Rs\") }\n", &["'-Rs'"][..]),
        ("pub fn show() -> Vec<u8> { query(\"-S\") }\n", &["'-S'"][..]),
    ] {
        fs::write(source.join("lib.rs"), format!("{inventory}{rogue}")).unwrap();
        let violations = unexcused_violations(&fake_root, rule);
        for option in options {
            assert!(
                violations.iter().any(|v| v.contains("apps/software/src/lib.rs")
                    && v.contains("command-line option")
                    && v.contains(option)),
                "the Packages rule must fail when lib.rs spells {option}: {violations:?}"
            );
        }
    }

    fs::write(source.join("lib.rs"), "pub fn installed() {}\n").unwrap();
    fs::write(source.join("inventory.rs"), inventory).unwrap();
    let violations = unexcused_violations(&fake_root, rule);
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("apps/software/src/inventory.rs") && violations[0].contains("xbps-query"),
        "{violations:?}"
    );

    let _ = fs::remove_dir_all(&fake_root);
}
