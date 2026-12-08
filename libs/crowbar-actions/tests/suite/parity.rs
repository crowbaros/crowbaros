// SPDX-License-Identifier: MIT
//! Repository-wide parity test (Milestone 4 spec #548, Testing Decision 3; ADR 0049).
//!
//! Fails when Studio Settings, Software, Monitor, the shell, or Base's launcher
//! writes a setting or runs a system command with code of its own where an OS
//! action, or a function of an action's module, exists in `crowbar-actions`.
//!
//! ## Extending this test for a new slice (#580-#584, Software, Monitor, shell)
//!
//! Add one [`ParityRule`] entry to [`COVERED_SURFACES`] naming:
//! 1. `surface`: the page or app covered;
//! 2. `actions`: the [`ActionId`] variants covering it;
//! 3. `required_calls`: the production file(s) that must call `crowbar_actions`;
//! 4. `forbidden_writes`: `(repo_relative_scan_paths, forbidden_tokens)` pairs
//!    catching direct file writes, bridge ops, or shell commands in production
//!    Rust source (non-`#[cfg(test)]`);
//! 5. `forbidden_files`: deleted legacy modules that must not reappear.
//!
//! [`every_action_id_is_covered_by_a_parity_rule`] enforces that every variant
//! in [`ActionId::ALL`] appears in [`COVERED_SURFACES`].

use crowbar_actions::ActionId;
use std::collections::HashSet;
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
    /// `(repo_relative_scan_paths, forbidden_tokens)` pairs scanned across
    /// production (non-`#[cfg(test)]`) Rust source.
    forbidden_writes: &'static [(&'static [&'static str], &'static [&'static str])],
    /// Legacy files deleted when the surface moved onto actions.
    forbidden_files: &'static [&'static str],
}

/// All desktop app crates checked by the parity suite for direct setting writes
/// where a `crowbar-actions` setting action exists.
const ALL_DESKTOP_SURFACES: &[&str] = &[
    "apps/studio-settings/src",
    "apps/software/src",
    "apps/monitor/src",
    "apps/shell/src",
];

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
                ALL_DESKTOP_SURFACES,
                &[
                    "appearance_path(",
                    "AppearancePaths::appearance_path",
                    "custom_wallpaper_path(",
                    "AppearancePaths::custom_wallpaper_path",
                ],
            ),
            (
                &["apps/studio-settings/src"],
                &[
                    "appearance.json",
                    "appearance.lock",
                    "current-theme.json",
                    "theme.ini",
                    "colors.css",
                    "wallpaper.raw",
                    "wallpaper::FILE_NAME",
                    "apply_theme(",
                    "sync_theme_store",
                    "ThemeStore::for_user",
                    "ThemeStore::new",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/settings.rs"],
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
                ALL_DESKTOP_SURFACES,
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
                &["apps/studio-settings/src"],
                &[
                    "\"input_config\"",
                    "\"configure_input\"",
                    "load_input_config",
                    "configure_input",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/input_config.rs"],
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
                ALL_DESKTOP_SURFACES,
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
                &["apps/studio-settings/src"],
                &[
                    "\"power_config\"",
                    "\"configure_power\"",
                    "load_power_config",
                    "configure_power",
                ],
            ),
        ],
        forbidden_files: &["apps/studio-settings/src/power_config.rs"],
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
            &["apps/shell/src"],
            &["[Desktop Entry]", "TryExec", "\"op\": \"launch\"", "\"op\":\"launch\""],
        )],
        forbidden_files: &[],
    },
    ParityRule {
        surface: "Studio Settings — Storage (Snapshots list)",
        actions: &[ActionId::SnapshotsList],
        required_calls: &[(
            "apps/studio-settings/src/storage.rs",
            &["crowbar_actions::snapshots::list"],
        )],
        forbidden_writes: &[(&["apps/studio-settings/src/storage.rs"], &["\"-n\""])],
        forbidden_files: &[],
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
            &["apps/studio-settings/src"],
            &["/usr/bin/sudo", "/usr/bin/foot", "\"sudo\"", "crowbar-snapshots"],
        )],
        forbidden_files: &[],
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
            &["apps/shell/src", "base/launcher/src"],
            &[
                "/usr/bin/sudo",
                "\"sudo\"",
                "/usr/bin/reboot",
                "/usr/bin/poweroff",
                "/usr/bin/zzz",
            ],
        )],
        forbidden_files: &[],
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
                &["apps/software/src"],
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
            // `apps/software/src/lib.rs` still queries `-l`/`-m` for the installed inventory (no action yet).
            (
                &[
                    "apps/software/src/transactions.rs",
                    "apps/software/src/workflow.rs",
                    "apps/software/src/main.rs",
                ],
                &["xbps-query"],
            ),
        ],
        forbidden_files: &[],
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
            ALL_DESKTOP_SURFACES,
            &[
                "/usr/local/bin/crowbar-install",
                "\"crowbar-install\"",
                ".crowbar-install.json",
                "/usr/share/crowbaros/recipes",
            ],
        )],
        forbidden_files: &[],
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
                ALL_DESKTOP_SURFACES,
                &[
                    "/run/crowbar-monitor/services",
                    "/var/service",
                    "/usr/bin/sv",
                    "supervise/",
                ],
            ),
            (
                &["apps/monitor/src"],
                &["\"sv\"", "/usr/bin/sudo", "\"sudo\"", "/usr/bin/foot"],
            ),
        ],
        forbidden_files: &[],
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
        forbidden_writes: &[
            (ALL_DESKTOP_SURFACES, THEME_APPLY_TOKENS),
            (&["base/launcher/src"], THEME_APPLY_TOKENS),
        ],
        forbidden_files: &[],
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
        forbidden_writes: &[(ALL_DESKTOP_SURFACES, WINDOWS_PROTOCOL_TOKENS)],
        forbidden_files: &[],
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

/// What only `crowbar_actions::appearance` may call: `crowbar-theme`'s own
/// functions that apply a theme and publish its background.
const THEME_APPLY_TOKENS: &[&str] = &["images::apply", "images::cycle"];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve repository root")
}

fn collect_rs_files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        if path.extension().and_then(|s| s.to_str()) == Some("rs") {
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
        collect_rs_files(&entry, out);
    }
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

/// Strips `#[cfg(test)] mod ... { ... }` blocks and comments from a Rust source
/// file while preserving all production code and string literals (including
/// code after `#[cfg(test)] use ...;` and out-of-line `#[cfg(test)] mod foo;`).
fn production_source(source: &str) -> String {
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
        if source[i..].starts_with("#[cfg(test)]") {
            let mut j = i + "#[cfg(test)]".len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if source[j..].starts_with("mod ")
                && let Some(rel_open) = source[j..].find('{')
                && !source[j..j + rel_open].contains(';')
            {
                let mut k = j + rel_open;
                let mut depth: usize = 0;
                while k < bytes.len() {
                    if bytes[k] == b'/' && k + 1 < bytes.len() && bytes[k + 1] == b'/' {
                        while k < bytes.len() && bytes[k] != b'\n' {
                            k += 1;
                        }
                        continue;
                    }
                    if bytes[k] == b'/' && k + 1 < bytes.len() && bytes[k + 1] == b'*' {
                        k = skip_block_comment(bytes, k);
                        continue;
                    }
                    if let Some((q, h)) = raw_string_start(bytes, k) {
                        k = skip_raw_string(bytes, q, h);
                        continue;
                    }
                    if bytes[k] == b'"' {
                        k = skip_normal_string(bytes, k);
                        continue;
                    }
                    if bytes[k] == b'{' {
                        depth += 1;
                    } else if bytes[k] == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    k += 1;
                }
                i = k;
                continue;
            }
        }
        let ch = source[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn check_rule_against(root: &Path, rule: &ParityRule) -> Vec<String> {
    let mut violations = Vec::new();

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
        for needle in *needles {
            if !prod.contains(needle) {
                violations.push(format!(
                    "[{}] {rel} must delegate through crowbar-actions (missing '{needle}')",
                    rule.surface
                ));
            }
        }
    }

    for (scan_paths, forbidden_tokens) in rule.forbidden_writes {
        let mut files = Vec::new();
        for rel in *scan_paths {
            collect_rs_files(&root.join(rel), &mut files);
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
                    violations.push(format!(
                        "[{}] {}: contains forbidden direct-write/command token '{needle}'",
                        rule.surface,
                        display.display()
                    ));
                }
            }
        }
    }

    violations
}

#[test]
fn parity_checker_fails_when_a_surface_speaks_the_windows_protocol_itself() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-win-{}-{stamp}-{id}", std::process::id()));
    for dir in ALL_DESKTOP_SURFACES {
        fs::create_dir_all(fake_root.join(dir)).unwrap();
        fs::write(fake_root.join(dir).join("main.rs"), "fn main() {}\n").unwrap();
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
fn parity_checker_fails_when_the_launcher_applies_a_theme_with_code_of_its_own() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-theme-{}-{stamp}-{id}", std::process::id()));
    for dir in ALL_DESKTOP_SURFACES {
        fs::create_dir_all(fake_root.join(dir)).unwrap();
        fs::write(fake_root.join(dir).join("main.rs"), "fn main() {}\n").unwrap();
    }
    let launcher = fake_root.join("base/launcher/src");
    fs::create_dir_all(&launcher).unwrap();
    let delegating = "pub fn apply(p: &P) { let _ = crowbar_actions::appearance::apply_theme(p, \"nord\", None); }\n\
                      pub fn cycle(p: &P) { let _ = crowbar_actions::appearance::cycle_background(p); }\n";
    fs::write(launcher.join("person_state.rs"), delegating).unwrap();
    let rule = COVERED_SURFACES
        .iter()
        .find(|r| r.surface == "The shell's theme switcher")
        .unwrap();
    assert_eq!(check_rule_against(&fake_root, rule), Vec::<String>::new());

    for (rogue, token) in [
        (
            "pub fn rogue(s: &S) { let _ = crowbar_theme::images::apply(s, \"nord\", None); }\n",
            "images::apply",
        ),
        (
            "use crowbar_theme::images;\npub fn rogue(s: &S) { let _ = images::cycle(s); }\n",
            "images::cycle",
        ),
    ] {
        fs::write(launcher.join("person_state.rs"), format!("{delegating}{rogue}")).unwrap();
        let violations = check_rule_against(&fake_root, rule);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("base/launcher/src/person_state.rs") && v.contains(token)),
            "the theme rule must fail when the launcher says {token}: {violations:?}"
        );

        fs::write(launcher.join("person_state.rs"), delegating).unwrap();
        fs::write(fake_root.join("apps/shell/src/main.rs"), rogue).unwrap();
        let violations = check_rule_against(&fake_root, rule);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("apps/shell/src/main.rs") && v.contains(token)),
            "the theme rule must fail when the shell says {token}: {violations:?}"
        );
        fs::write(fake_root.join("apps/shell/src/main.rs"), "fn main() {}\n").unwrap();
    }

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
    let mut violations = Vec::new();
    for rule in COVERED_SURFACES {
        violations.extend(check_rule_against(&root, rule));
    }
    assert!(
        violations.is_empty(),
        "Parity violations detected (ADR 0049 — surfaces must call crowbar-actions instead of writing settings or running commands with code of their own):\n{}",
        violations.join("\n")
    );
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
fn parity_checker_fails_when_input_or_power_page_writes_its_own_file_again() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let fake_root = std::env::temp_dir().join(format!("cb-parity-neg-{}-{stamp}-{id}", std::process::id()));

    for dir in ALL_DESKTOP_SURFACES {
        fs::create_dir_all(fake_root.join(dir)).unwrap();
    }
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
