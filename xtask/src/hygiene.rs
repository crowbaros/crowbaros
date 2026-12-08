// SPDX-License-Identifier: MIT
//! What a crate's sources may hold: `unsafe` code in the files named for
//! it, and names and words that have one owner.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use crate::source::{Token, read_code, read_rust_sources};

/// Every file of both workspaces' crates that holds `unsafe` code outside
/// tests, and why each must: a file under a crate's `src`, or the build
/// script at its root, which Cargo compiles too. No other file may hold
/// any, and an entry that holds none now must leave the list. An entry that names a directory
/// stands for the files inside it: `fulcrum-sys` alone has one, since the
/// bindings are all that crate is.
const UNSAFE_FILES: &[(&str, &str)] = &[
    (
        "apps/viewer/src/pdf_document.rs",
        "the limits on the program that reads a PDF are set in that child before it runs, which only `pre_exec` can do",
    ),
    (
        "base/helpers/src/crypt.rs",
        "a password is hashed by libcrypt's reentrant calls, C functions that work in buffers of ours",
    ),
    (
        "base/helpers/src/sys.rs",
        "a command takes its account in its child before it runs, which only `pre_exec` can do, a descriptor is kept across exec, and init and a process group are sent signals",
    ),
    (
        "base/launcher/src/sys.rs",
        "a command drops root for the person's account, takes a session of its own, and is made to end with its parent, each in its child before it runs",
    ),
    (
        "base/person/src/account.rs",
        "an account is looked up in the password database with libc's reentrant calls, and its groups and IDs are taken with `setgroups`, `setresgid`, and `setresuid`",
    ),
    (
        "compositor/sys/src",
        "Fulcrum's bindings to DRM, GBM, EGL and GLES, libinput, xkbcommon, and the kernel's buffers and sync objects are kept in this one crate, each behind a safe interface",
    ),
    (
        "lever/client/src/sys.rs",
        "the client waits on several descriptors with `poll` and hears Ctrl-C through a handler installed with `sigaction`",
    ),
    (
        "lever/src/sys/fds.rs",
        "descriptors are polled, made non-blocking, and given a mode by their numbers, and random bytes are asked of the kernel",
    ),
    (
        "lever/src/sys/process.rs",
        "Lever adopts and reaps orphaned processes, watches processes through pidfds and the kernel's process events, and signals them",
    ),
    (
        "lever/src/sys/signals.rs",
        "the handlers that tell Lever to stop and that a child has ended are installed with `sigaction` and write to a pipe",
    ),
    (
        "lever/src/sys/spawn.rs",
        "a child is put in its process group and cgroup before it runs, which only `pre_exec` can do, and its group is sent signals",
    ),
    (
        "libs/crowbar-actions/src/terminal.rs",
        "the signal handlers that put the terminal back when the person stops a command are installed with `sigaction`",
    ),
    (
        "libs/crowbar-fs/src/inotify.rs",
        "the one inotify wrapper reads the kernel's event records from a byte buffer",
    ),
    (
        "libs/crowbar-fs/src/read.rs",
        "a file beneath a folder is opened and examined without following a link, by descriptor",
    ),
    (
        "libs/crowbar-ipc/src/frames/stream.rs",
        "a connection is made without blocking and waited for with `poll`",
    ),
    (
        "libs/crowbar-ipc/src/peer.rs",
        "who is at the other end of a socket is asked of the kernel",
    ),
    (
        "libs/crowbar-ipc/src/secret.rs",
        "the person's password is zeroed with writes the compiler may not leave out",
    ),
    (
        "libs/crowbar-ipc/src/shell_control.rs",
        "the control channel the shell is handed is adopted by its descriptor's number",
    ),
    (
        "libs/crowbar-vendor-apps/src/sys.rs",
        "a recipe's step is set up in its child before it runs, and stopped with the signals the person sends",
    ),
];

/// The files and folders the person's settings and what the system ships are
/// kept in, each with the one crate that names it. Every other crate takes
/// the name from that crate, so each has one definition of where it is. A
/// name is spelled wherever a string holds it as whole path segments: at the
/// string's start or after a `/`, and at its end or before a `/`.
const SETTINGS_FILE_OWNERS: &[(&str, &str)] = &[
    ("appearance.json", "libs/crowbar-theme"),
    ("current-theme.json", "libs/crowbar-theme"),
    ("wallpaper.rgba", "libs/crowbar-theme"),
    ("input.json", "libs/crowbar-actions"),
    ("power.json", "libs/crowbar-actions"),
    ("drawer.json", "libs/crowbar-protocol"),
    ("lever.json", "libs/crowbar-protocol"),
    ("dock.json", "base/launcher"),
    ("files.json", "apps/files"),
    (".config/crowbaros", "libs/crowbar-fs"),
    ("/usr/share/crowbaros/themes", "libs/crowbar-theme"),
    ("/usr/share/crowbaros-shell", "libs/crowbar-theme"),
    ("/usr/share/crowbaros/recipes", "libs/crowbar-actions"),
];

/// Words that carry a meaning between programs, each with the one crate
/// that writes and reads them. Text that holds such words anywhere else,
/// outside tests, is a second definition of what they mean.
const PHRASE_OWNERS: &[(&str, &str)] = &[
    ("at Fulcrum's ask", "libs/crowbar-ipc"),
    ("mcp__crowbar__", "libs/crowbar-protocol"),
];

/// Strings outside an owner's crate that still spell a name of
/// [`SETTINGS_FILE_OWNERS`] or words of [`PHRASE_OWNERS`], each as its file
/// and the string as the source has it. No other string may, and an entry
/// its file no longer holds must leave the list, so it can only shrink.
const STILL_SPELLED: &[(&str, &str)] = &[
    (
        "apps/lever-settings/src/gallery.rs",
        "/home/crowbar/.config/crowbaros/{}",
    ),
    (
        "apps/lever-settings/src/gallery.rs",
        "/usr/share/crowbaros/recipes/{recipe}.toml",
    ),
    (
        "apps/lever-settings/src/gallery.rs",
        "~/.config/crowbaros/harnesses/opencode-work",
    ),
    ("lever/src/settings.rs", "~/.config/crowbaros/harnesses/{}"),
    (
        "libs/crowbar-actions/src/describe/vendor_apps.rs",
        "List every vendor-app recipe CrowbarOS ships ({}) or the person created (~/.config/crowbaros/recipes) — such as antigravity-cli, claude-code, codex, google-chrome, and t3-code — along with whether each is installed and its reported version. Runs as the person with no root and no ask. Check this before installing a vendor app; if no recipe exists yet, create one with vendor-apps save.",
    ),
    (
        "libs/crowbar-actions/src/describe/vendor_apps.rs",
        "Validate and save a vendor-app recipe in ~/.config/crowbaros/recipes/<name>.toml so vendor-apps install, update, remove, and Packages can manage the app. Pass either a structured 'recipe' object (matching the schema below) or raw 'toml' text, never both. Set check_release=true to verify the upstream release, asset for this machine, and its checksum (a SHA-256, or the SHA-512 a release manifest gives) against the vendor's origin before saving. A person's recipe takes precedence over a shipped recipe of the same name. Runs as the person with no root and no ask.",
    ),
];

/// Runtime paths and environment names that two crates of the root
/// workspace still spell, outside tests. Every other string that starts
/// with `/run/crowbar`, or is a name of the form `CROWBAR_…`, is spelled in
/// one crate, and the others take it from there. An entry that two crates
/// no longer spell must leave the list, so it can only shrink.
const RUNTIME_NAMES_SPELLED_TWICE: &[&str] = &[];

pub(crate) fn check_names_with_one_owner(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        if manifest_path.starts_with(repo_root.join("compositor")) || manifest_path.starts_with(repo_root.join("xtask"))
        {
            continue;
        }
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if src.is_dir()
            && let Err(err) = read_rust_sources(repo_root, &src, &mut files)
        {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    let mut spelled = names_spelled_outside_their_owner(&files, SETTINGS_FILE_OWNERS);
    spelled.extend(phrases_spelled_outside_their_owner(&files, PHRASE_OWNERS));
    errors.extend(still_spelled_errors(&spelled, STILL_SPELLED));
    errors.extend(runtime_name_errors(&files, RUNTIME_NAMES_SPELLED_TWICE));
}

fn is_runtime_name(text: &str) -> bool {
    text.starts_with("/run/crowbar")
        || text.strip_prefix("CROWBAR_").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        })
}

fn runtime_name_errors(files: &[(String, String)], spelled_twice: &[&str]) -> Vec<String> {
    let mut spelled: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for file in read_code(files) {
        if file.test_only {
            continue;
        }
        let owner = file
            .path
            .split_once("/src/")
            .map_or(file.path.as_str(), |(owner, _)| owner);
        for token in file.code {
            if let Token::Text(text) = token
                && is_runtime_name(&text)
            {
                spelled.entry(text).or_default().insert(owner);
            }
        }
    }
    let mut errors = Vec::new();
    for (name, owners) in &spelled {
        if owners.len() > 1 && !spelled_twice.contains(&name.as_str()) {
            let owners: Vec<String> = owners.iter().map(|owner| format!("`{owner}`")).collect();
            errors.push(format!(
                "`{name}` is spelled in {}: a runtime path or an environment name is spelled in one crate, and the others take it from there",
                owners.join(" and ")
            ));
        }
    }
    for name in spelled_twice {
        if spelled.get(*name).is_none_or(|owners| owners.len() < 2) {
            errors.push(format!(
                "RUNTIME_NAMES_SPELLED_TWICE lists `{name}`, but two crates no longer spell it: remove the entry"
            ));
        }
    }
    errors
}

/// A string outside an owner's crate that spells what the owner alone may.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Spelled {
    path: String,
    literal: String,
    error: String,
}

/// The errors for each string of `spelled` that `still` does not excuse, and
/// for each entry of `still` that excuses none.
fn still_spelled_errors(spelled: &BTreeSet<Spelled>, still: &[(&str, &str)]) -> Vec<String> {
    let excused = |found: &Spelled| still.contains(&(found.path.as_str(), found.literal.as_str()));
    let mut errors: Vec<String> = spelled
        .iter()
        .filter(|found| !excused(found))
        .map(|found| format!("{}: {}: {:?}", found.path, found.error, found.literal))
        .collect();
    for (path, literal) in still {
        if !spelled
            .iter()
            .any(|found| found.path == *path && found.literal == *literal)
        {
            errors.push(format!(
                "STILL_SPELLED lists {literal:?} in `{path}`, but the file no longer spells a name or words with one owner there: remove the entry"
            ));
        }
    }
    errors
}

fn phrases_spelled_outside_their_owner(files: &[(String, String)], owners: &[(&str, &str)]) -> BTreeSet<Spelled> {
    let mut spelled = BTreeSet::new();
    for file in read_code(files) {
        if file.test_only {
            continue;
        }
        let path = file.path;
        for token in file.code {
            let Token::Text(text) = token else {
                continue;
            };
            for (phrase, owner) in owners {
                if text.contains(phrase) && !path.starts_with(&format!("{owner}/src/")) {
                    spelled.insert(Spelled {
                        path: path.clone(),
                        literal: text.clone(),
                        error: format!(
                            "the words `{phrase}` are written and read by `{owner}`; ask it what a message means and do not match its text"
                        ),
                    });
                }
            }
        }
    }
    spelled
}

/// Whether `text` holds `name` as whole path segments: at its start or
/// after a `/`, and at its end or before a `/`. A name that starts with a
/// `/` brings that one with it.
fn names_as_path_segments(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(start, found)| {
        let (before, after) = (&text[..start], &text[start + found.len()..]);
        (before.is_empty() || before.ends_with('/') || name.starts_with('/'))
            && (after.is_empty() || after.starts_with('/'))
    })
}

fn names_spelled_outside_their_owner(files: &[(String, String)], owners: &[(&str, &str)]) -> BTreeSet<Spelled> {
    let mut spelled = BTreeSet::new();
    for file in read_code(files) {
        if file.test_only {
            continue;
        }
        let path = file.path;
        for token in file.code {
            let Token::Text(text) = token else {
                continue;
            };
            for (name, owner) in owners {
                if names_as_path_segments(&text, name) && !path.starts_with(&format!("{owner}/src/")) {
                    spelled.insert(Spelled {
                        path: path.clone(),
                        literal: text.clone(),
                        error: format!(
                            "`{name}` is named by `{owner}`; take the name from there and do not spell it again"
                        ),
                    });
                }
            }
        }
    }
    spelled
}

/// Reads what Cargo compiles of the crate at `manifest_path` outside its
/// tests: every Rust file under its `src`, and a `build.rs` beside the
/// manifest. Each path is from `repo_root`.
fn read_member_sources(
    repo_root: &Path,
    manifest_path: &Path,
    files: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let Some(member) = manifest_path.parent() else {
        return Ok(());
    };
    let src = member.join("src");
    if src.is_dir() {
        read_rust_sources(repo_root, &src, files)?;
    }
    let build_script = member.join("build.rs");
    if build_script.is_file() {
        let source = fs::read_to_string(&build_script)
            .map_err(|err| format!("failed to read {}: {err}", build_script.display()))?;
        files.push((
            build_script
                .strip_prefix(repo_root)
                .unwrap_or(&build_script)
                .to_path_buf(),
            source,
        ));
    }
    Ok(())
}

pub(crate) fn check_unsafe_code(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        if let Err(err) = read_member_sources(repo_root, manifest_path, &mut files) {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    errors.extend(unsafe_code_errors(&files, UNSAFE_FILES));
}

fn unsafe_code_errors(files: &[(String, String)], allowed: &[(&str, &str)]) -> Vec<String> {
    let holds_unsafe: BTreeSet<&str> = read_code(files)
        .into_iter()
        .filter(|file| {
            !file.test_only
                && file
                    .code
                    .iter()
                    .any(|token| matches!(token, Token::Ident(word) if word == "unsafe"))
        })
        .map(|file| file.path.as_str())
        .collect();
    let mut errors = Vec::new();
    let covers = |entry: &str, path: &str| {
        path == entry
            || (!entry.ends_with(".rs") && path.strip_prefix(entry).is_some_and(|inside| inside.starts_with('/')))
    };
    for path in &holds_unsafe {
        if !allowed.iter().any(|(entry, _)| covers(entry, path)) {
            errors.push(format!(
                "{path}: a crate holds `unsafe` code only in the files UNSAFE_FILES names; use a safe call from `rustix` or a library of ours, or name the file there with the reason"
            ));
        }
    }
    for (entry, reason) in allowed {
        if !holds_unsafe.iter().any(|path| covers(entry, path)) {
            errors.push(format!(
                "UNSAFE_FILES lists `{entry}`, kept because \"{reason}\", but it holds no `unsafe` code now: remove the entry"
            ));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_file_name_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
        still_spelled_errors(&names_spelled_outside_their_owner(files, owners), &[])
    }

    fn phrase_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
        still_spelled_errors(&phrases_spelled_outside_their_owner(files, owners), &[])
    }

    #[test]
    fn a_name_with_one_owner_is_matched_as_whole_path_segments() {
        let name = ".config/crowbaros";
        for spells_it in [
            ".config/crowbaros",
            "~/.config/crowbaros",
            ".config/crowbaros/recipes",
            "~/.config/crowbaros/harnesses/{slug}",
            "{home}/.config/crowbaros/",
        ] {
            assert!(names_as_path_segments(spells_it, name), "{spells_it}");
        }
        for spells_another in [
            ".config/crowbaros-shell",
            ".config/crowbaros.d/recipes",
            "my.config/crowbaros",
            "~/.config/crowbarosd/x and ~/x.config/crowbaros",
            "kept in .config/crowbaros, by default",
            ".config",
            "",
        ] {
            assert!(!names_as_path_segments(spells_another, name), "{spells_another}");
        }
        assert!(names_as_path_segments(
            "~/.config/crowbaros-shell and ~/.config/crowbaros/themes",
            name
        ));

        let rooted = "/usr/share/crowbaros/recipes";
        assert!(names_as_path_segments(
            "/usr/share/crowbaros/recipes/{recipe}.toml",
            rooted
        ));
        assert!(names_as_path_segments("{root}/usr/share/crowbaros/recipes", rooted));
        assert!(!names_as_path_segments("/usr/share/crowbaros/recipes.d", rooted));
        assert!(!names_as_path_segments("/usr/share/crowbaros", rooted));
    }

    #[test]
    fn a_folder_with_one_owner_is_not_spelled_with_more_path_after_it() {
        let owners = [
            (".config/crowbaros", "libs/crowbar-fs"),
            ("appearance.json", "libs/crowbar-theme"),
            ("/usr/share/crowbaros-shell", "libs/crowbar-theme"),
        ];
        let files = [
            (
                "libs/crowbar-fs/src/paths.rs".to_owned(),
                "pub const CONFIG_DIR: &str = \".config/crowbaros\";\n".to_owned(),
            ),
            (
                "libs/crowbar-theme/src/store.rs".to_owned(),
                concat!(
                    "pub const SHELL_ASSETS_DIR: &str = \"/usr/share/crowbaros-shell\";\n",
                    "const SAVED: &str = \".config/crowbaros/appearance.json\";\n",
                )
                .to_owned(),
            ),
            (
                "libs/crowbar-vendor-apps/src/store.rs".to_owned(),
                concat!(
                    "const RECIPES: &str = \".config/crowbaros/recipes\";\n",
                    "const AGAIN: &str = \".config/crowbaros/recipes\";\n",
                    "const OTHER: &str = \".config/crowbaros-recipes\";\n",
                    "const ICONS: &str = \"/usr/share/crowbaros-shell/icons\";\n",
                    "const SHELLS: &str = \"/usr/share/crowbaros-shells\";\n",
                )
                .to_owned(),
            ),
        ];
        assert_eq!(
            settings_file_name_errors(&files, &owners),
            [
                "libs/crowbar-theme/src/store.rs: `.config/crowbaros` is named by `libs/crowbar-fs`; take the name from there and do not spell it again: \".config/crowbaros/appearance.json\"",
                "libs/crowbar-vendor-apps/src/store.rs: `.config/crowbaros` is named by `libs/crowbar-fs`; take the name from there and do not spell it again: \".config/crowbaros/recipes\"",
                "libs/crowbar-vendor-apps/src/store.rs: `/usr/share/crowbaros-shell` is named by `libs/crowbar-theme`; take the name from there and do not spell it again: \"/usr/share/crowbaros-shell/icons\"",
            ]
        );
    }

    #[test]
    fn a_string_still_to_be_fixed_is_let_be_until_its_file_no_longer_holds_it() {
        let names = [(".config/crowbaros", "libs/crowbar-fs")];
        let phrases = [("mcp__crowbar__", "libs/crowbar-protocol")];
        let files = [
            (
                "apps/lever-settings/src/state/wizard.rs".to_owned(),
                "const HOME: &str = \"~/.config/crowbaros/harnesses/{slug}\";\nconst SAID: &str = \"kept in \\\"~/.config/crowbaros/\\\"\";\n".to_owned(),
            ),
            (
                "lever/src/mcp.rs".to_owned(),
                "fn full(name: &str) -> String { format!(\"mcp__crowbar__{name}\") }\n".to_owned(),
            ),
        ];
        let spelled = |files: &[(String, String)]| {
            let mut spelled = names_spelled_outside_their_owner(files, &names);
            spelled.extend(phrases_spelled_outside_their_owner(files, &phrases));
            spelled
        };
        let still = [
            (
                "apps/lever-settings/src/state/wizard.rs",
                "~/.config/crowbaros/harnesses/{slug}",
            ),
            (
                "apps/lever-settings/src/state/wizard.rs",
                "kept in \\\"~/.config/crowbaros/\\\"",
            ),
            ("lever/src/mcp.rs", "mcp__crowbar__{name}"),
        ];
        assert_eq!(still_spelled_errors(&spelled(&files), &still), Vec::<String>::new());

        assert_eq!(
            still_spelled_errors(&spelled(&files), &still[..1]),
            [
                "apps/lever-settings/src/state/wizard.rs: `.config/crowbaros` is named by `libs/crowbar-fs`; take the name from there and do not spell it again: \"kept in \\\\\\\"~/.config/crowbaros/\\\\\\\"\"",
                "lever/src/mcp.rs: the words `mcp__crowbar__` are written and read by `libs/crowbar-protocol`; ask it what a message means and do not match its text: \"mcp__crowbar__{name}\"",
            ]
        );

        assert_eq!(
            still_spelled_errors(&spelled(&files[..1]), &still),
            [
                "STILL_SPELLED lists \"mcp__crowbar__{name}\" in `lever/src/mcp.rs`, but the file no longer spells a name or words with one owner there: remove the entry"
            ]
        );
        let elsewhere = [("lever/src/mcp.rs", "~/.config/crowbaros/harnesses/{slug}")];
        let errors = still_spelled_errors(&spelled(&files[..1]), &elsewhere);
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[2].starts_with("STILL_SPELLED lists "), "{errors:?}");
    }

    #[test]
    fn a_settings_file_is_named_in_one_crate_and_nowhere_else() {
        let owners = [("appearance.json", "libs/crowbar-theme")];
        let files = [
            (
                "libs/crowbar-theme/src/store.rs".to_owned(),
                "pub const APPEARANCE_FILE_NAME: &str = \"appearance.json\";\n".to_owned(),
            ),
            (
                "apps/shell/src/theme.rs".to_owned(),
                concat!(
                    "// reads appearance.json\n",
                    "fn path() -> PathBuf { config(crowbar_theme::APPEARANCE_FILE_NAME) }\n",
                    "const NOTE: &str = \"saved in appearance.json, beside the theme\";\n",
                    "#[cfg(test)]\nmod tests { const FILE: &str = \"appearance.json\"; }\n",
                )
                .to_owned(),
            ),
            (
                "apps/shell/src/main.rs".to_owned(),
                "mod theme;\n#[cfg(test)]\nmod tests;\n".to_owned(),
            ),
            (
                "apps/shell/src/tests.rs".to_owned(),
                "const FILE: &str = \"appearance.json\";\n".to_owned(),
            ),
        ];
        assert_eq!(settings_file_name_errors(&files, &owners), Vec::<String>::new());

        let spelled_again = [(
            "base/portal/src/appearance.rs".to_owned(),
            "fn path(dir: &Path) -> PathBuf { dir.join(\"appearance.json\") }\nconst RAW: &str = r#\"appearance.json\"#;\n"
                .to_owned(),
        )];
        let errors = settings_file_name_errors(&spelled_again, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");

        assert!(
            errors[0].starts_with("base/portal/src/appearance.rs: `appearance.json` is named by `libs/crowbar-theme`"),
            "{errors:?}"
        );

        let under_a_folder = [(
            "apps/files/src/state.rs".to_owned(),
            "const SAVED: &str = \".config/crowbaros/appearance.json\";\nconst OTHER: &str = \"my-appearance.json\";\n"
                .to_owned(),
        )];
        let errors = settings_file_name_errors(&under_a_folder, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[test]
    fn words_that_carry_a_meaning_between_programs_are_written_in_one_crate() {
        let owners = [("at Fulcrum's ask", "libs/crowbar-ipc")];
        let files = [
            (
                "libs/crowbar-ipc/src/root_helper/ask.rs".to_owned(),
                "const REFUSED: &str = \"Refused at Fulcrum's ask\";\n".to_owned(),
            ),
            (
                "apps/monitor/src/services.rs".to_owned(),
                "/// Waits for the person's yes at Fulcrum's ask.\nfn run() {}\n#[cfg(test)]\nmod tests { const NO: &str = \"Refused at Fulcrum's ask.\"; }\n"
                    .to_owned(),
            ),
        ];
        assert_eq!(phrase_errors(&files, &owners), Vec::<String>::new());

        let matched_by_hand = [(
            "lever/src/service/root_asks.rs".to_owned(),
            "fn refused(message: &str) -> bool { message.starts_with(\"Refused at Fulcrum's ask\") }\n".to_owned(),
        )];
        let errors = phrase_errors(&matched_by_hand, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("lever/src/service/root_asks.rs: the words `at Fulcrum's ask`"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_crate_holds_unsafe_code_only_in_the_files_named_for_it() {
        let files = [
            (
                "apps/viewer/src/pdf.rs".to_owned(),
                "fn run() { unsafe { limit() } }\n".to_owned(),
            ),
            (
                "apps/viewer/src/page.rs".to_owned(),
                "// unsafe\nconst NOTE: &str = \"unsafe\";\nfn draw() {}\n".to_owned(),
            ),
            (
                "apps/monitor/src/system.rs".to_owned(),
                "fn uid() -> u32 { 0 }\n#[cfg(test)]\nmod tests { fn t() { unsafe { libc::getuid() }; } }\n".to_owned(),
            ),
            (
                "apps/monitor/src/main.rs".to_owned(),
                "mod system;\n#[cfg(test)]\nmod tests;\n".to_owned(),
            ),
            (
                "apps/monitor/src/tests.rs".to_owned(),
                "fn t() { unsafe { libc::getuid() }; }\n".to_owned(),
            ),
        ];
        let named = [("apps/viewer/src/pdf.rs", "the child's limits are set before it runs")];
        assert_eq!(unsafe_code_errors(&files, &named), Vec::<String>::new());

        let errors = unsafe_code_errors(&files, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("apps/viewer/src/pdf.rs: a crate holds `unsafe` code only"),
            "{errors:?}"
        );

        let stale = [named[0], ("apps/viewer/src/page.rs", "it once mapped a file")];
        let errors = unsafe_code_errors(&files, &stale);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("`apps/viewer/src/page.rs`") && errors[0].contains("remove the entry"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_build_script_is_read_with_the_sources_it_is_compiled_beside() {
        let root = std::env::temp_dir().join(format!("xtask-build-script-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| -> PathBuf {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        let manifests = [
            write("libs/probe/Cargo.toml", "[package]\nname = \"probe\"\n"),
            write("libs/plain/Cargo.toml", "[package]\nname = \"plain\"\n"),
        ];
        write("libs/probe/src/lib.rs", "pub fn run() {}\n");
        write("libs/probe/build.rs", "fn main() { unsafe { probe() } }\n");
        write("libs/probe/tests/build.rs", "fn t() { unsafe { probe() } }\n");
        write("libs/probe/src/build.rs", "pub fn plan() {}\n");
        write("libs/plain/src/lib.rs", "pub fn run() {}\n");
        write(
            "libs/plain/build.rs",
            "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); }\n",
        );
        write("libs/build.rs", "fn main() { unsafe { probe() } }\n");

        let mut files = Vec::new();
        for manifest in &manifests {
            read_member_sources(&root, manifest, &mut files).unwrap();
        }
        let _ = fs::remove_dir_all(&root);
        let mut files: Vec<(String, String)> = files
            .into_iter()
            .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
            .collect();
        files.sort();
        let read: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            read,
            [
                "libs/plain/build.rs",
                "libs/plain/src/lib.rs",
                "libs/probe/build.rs",
                "libs/probe/src/build.rs",
                "libs/probe/src/lib.rs",
            ]
        );

        let errors = unsafe_code_errors(&files, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("libs/probe/build.rs: a crate holds `unsafe` code only"),
            "{errors:?}"
        );
        let named = [(
            "libs/probe/build.rs",
            "the library it links is probed through its C interface",
        )];
        assert_eq!(unsafe_code_errors(&files, &named), Vec::<String>::new());
    }

    #[test]
    fn an_entry_that_names_a_directory_stands_for_the_files_inside_it() {
        let files = [
            (
                "compositor/sys/src/drm.rs".to_owned(),
                "fn mode() { unsafe { ioctl() } }\n".to_owned(),
            ),
            (
                "compositor/sys/src/gles/frame.rs".to_owned(),
                "fn draw() { unsafe { clear() } }\n".to_owned(),
            ),
            (
                "compositor/sys/src-old/drm.rs".to_owned(),
                "fn mode() { unsafe { ioctl() } }\n".to_owned(),
            ),
            (
                "compositor/src/state.rs".to_owned(),
                "fn run() { unsafe { ioctl() } }\n".to_owned(),
            ),
        ];
        let bindings = ("compositor/sys/src", "the bindings are all this crate is");
        let errors = unsafe_code_errors(&files, &[bindings]);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("compositor/src/state.rs: "), "{errors:?}");
        assert!(errors[1].starts_with("compositor/sys/src-old/drm.rs: "), "{errors:?}");

        let stale = [bindings, ("lever/src/sys", "it once held the system calls")];
        let errors = unsafe_code_errors(&files[..2], &stale);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("`lever/src/sys`") && errors[0].contains("remove the entry"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_runtime_path_or_an_environment_name_is_spelled_in_one_crate() {
        let files = [
            (
                "libs/crowbar-ipc/src/settings_bridge.rs".to_owned(),
                concat!(
                    "pub const SOCKET_ENV: &str = \"CROWBAR_DISPLAY_SOCKET\";\n",
                    "pub const DEFAULT_SOCKET_PATH: &str = \"/run/crowbar-displays/socket\";\n",
                    "pub const TOP: &str = \"/run/crowbar-storage/top\";\n",
                    "const AGAIN: &str = \"CROWBAR_DISPLAY_SOCKET\";\n",
                )
                .to_owned(),
            ),
            (
                "libs/crowbar-ipc/src/peer.rs".to_owned(),
                "const SAME_CRATE: &str = \"/run/crowbar-displays/socket\";\n".to_owned(),
            ),
            (
                "base/helpers/src/main.rs".to_owned(),
                concat!(
                    "mod displays;\n#[cfg(test)]\nmod checks;\n",
                    "// reads CROWBAR_DISPLAY_SOCKET, by default /run/crowbar-displays/socket\n",
                    "const HELP: &str = \"set CROWBAR_DISPLAY_SOCKET to the socket\";\n",
                    "const OTHER: &str = \"/var/run/crowbar-displays/socket\";\n",
                    "const LOWER: &str = \"CROWBAR_display\";\n",
                    "const BARE: &str = \"CROWBAR_\";\n",
                    "const OWN: &str = \"CROWBAR_HELPERS_LOG\";\n",
                    "#[cfg(test)]\nmod tests { const ENV: &str = \"CROWBAR_DISPLAY_SOCKET\"; }\n",
                )
                .to_owned(),
            ),
            (
                "base/helpers/src/checks.rs".to_owned(),
                "const TOP: &str = \"/run/crowbar-storage/top\";\n".to_owned(),
            ),
        ];
        assert_eq!(runtime_name_errors(&files, &[]), Vec::<String>::new());

        let mut spelled_again = files.to_vec();
        spelled_again.push((
            "base/helpers/src/displays.rs".to_owned(),
            "const ENV: &str = \"CROWBAR_DISPLAY_SOCKET\";\nconst TOP: &str = r\"/run/crowbar-storage/top\";\n"
                .to_owned(),
        ));
        spelled_again.push((
            "lever/client/src/main.rs".to_owned(),
            "const ENV: &str = \"CROWBAR_DISPLAY_SOCKET\";\n".to_owned(),
        ));
        assert_eq!(
            runtime_name_errors(&spelled_again, &[]),
            [
                "`/run/crowbar-storage/top` is spelled in `base/helpers` and `libs/crowbar-ipc`: a runtime path or an environment name is spelled in one crate, and the others take it from there",
                "`CROWBAR_DISPLAY_SOCKET` is spelled in `base/helpers` and `lever/client` and `libs/crowbar-ipc`: a runtime path or an environment name is spelled in one crate, and the others take it from there",
            ]
        );
    }

    #[test]
    fn a_name_let_be_spelled_twice_leaves_the_list_once_one_crate_spells_it() {
        let twice = [
            (
                "libs/crowbar-ipc/src/root_helper.rs".to_owned(),
                "pub const ENV_THREAD_ID: &str = \"CROWBAR_THREAD_ID\";\n".to_owned(),
            ),
            (
                "libs/crowbar-actions/src/windows.rs".to_owned(),
                "const THREAD: &str = \"CROWBAR_THREAD_ID\";\n".to_owned(),
            ),
        ];
        assert_eq!(
            runtime_name_errors(&twice, &["CROWBAR_THREAD_ID"]),
            Vec::<String>::new()
        );
        assert_eq!(runtime_name_errors(&twice, &[]).len(), 1);

        for remaining in [&twice[..1], &[]] {
            assert_eq!(
                runtime_name_errors(remaining, &["CROWBAR_THREAD_ID"]),
                [
                    "RUNTIME_NAMES_SPELLED_TWICE lists `CROWBAR_THREAD_ID`, but two crates no longer spell it: remove the entry"
                ]
            );
        }
    }

    #[test]
    fn a_file_is_test_code_by_how_it_is_declared_and_not_by_its_name() {
        let spelled = "const FILE: &str = \"appearance.json\";\nconst NO: &str = \"Refused at Fulcrum's ask\";\nfn t() { unsafe { libc::getuid() }; }\n";
        let files = |declaration: &str| {
            [
                ("apps/shell/src/main.rs".to_owned(), declaration.to_owned()),
                ("apps/shell/src/tree_tests.rs".to_owned(), spelled.to_owned()),
                ("apps/shell/src/tests.rs".to_owned(), spelled.to_owned()),
            ]
        };
        let names = [("appearance.json", "libs/crowbar-theme")];
        let phrases = [("at Fulcrum's ask", "libs/crowbar-ipc")];

        let declared_for_tests = files("#[cfg(test)]\nmod tree_tests;\n#[cfg(test)]\nmod tests;\n");
        assert_eq!(unsafe_code_errors(&declared_for_tests, &[]), Vec::<String>::new());
        assert_eq!(
            settings_file_name_errors(&declared_for_tests, &names),
            Vec::<String>::new()
        );
        assert_eq!(phrase_errors(&declared_for_tests, &phrases), Vec::<String>::new());

        let declared_for_every_build = files("mod tree_tests;\nmod tests;\n");
        for errors in [
            unsafe_code_errors(&declared_for_every_build, &[]),
            settings_file_name_errors(&declared_for_every_build, &names),
            phrase_errors(&declared_for_every_build, &phrases),
        ] {
            assert_eq!(errors.len(), 2, "{errors:?}");
            assert!(errors[0].starts_with("apps/shell/src/tests.rs: "), "{errors:?}");
            assert!(errors[1].starts_with("apps/shell/src/tree_tests.rs: "), "{errors:?}");
        }
    }
}
