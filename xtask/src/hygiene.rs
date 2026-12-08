// SPDX-License-Identifier: MIT
//! What a crate's sources may hold: `unsafe` code in the files named for
//! it, and names and words that have one owner.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use crate::source::{Token, read_code, read_rust_sources};

/// The files of the apps and the libraries that hold `unsafe` code outside
/// tests, and why each must. Their other files may hold none, and a file
/// named here that holds none now must leave the list.
const APP_UNSAFE_FILES: &[(&str, &str)] = &[
    (
        "apps/viewer/src/pdf_document.rs",
        "the limits on the program that reads a PDF are set in that child before it runs, which only `pre_exec` can do",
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

/// The files and folders the person's settings and the system's themes are
/// kept in, each with the one crate that names it. Every other crate takes
/// the name from that crate, so each has one definition of where it is.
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
];

/// Words that carry a meaning between programs, each with the one crate
/// that writes and reads them. Text that holds such words anywhere else,
/// outside tests, is a second definition of what they mean.
const PHRASE_OWNERS: &[(&str, &str)] = &[("at Fulcrum's ask", "libs/crowbar-ipc")];

pub(crate) fn check_settings_file_names(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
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
    errors.extend(settings_file_name_errors(&files, SETTINGS_FILE_OWNERS));
    errors.extend(phrase_errors(&files, PHRASE_OWNERS));
}

fn phrase_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
    let mut errors = BTreeSet::new();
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
                    errors.insert(format!(
                        "{path}: the words `{phrase}` are written and read by `{owner}`; ask it what a message means and do not match its text"
                    ));
                }
            }
        }
    }
    errors.into_iter().collect()
}

fn settings_file_name_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
    let mut errors = BTreeSet::new();
    for file in read_code(files) {
        if file.test_only {
            continue;
        }
        let path = file.path;
        for token in file.code {
            let Token::Text(text) = token else {
                continue;
            };
            let names = |name: &str| {
                text.strip_suffix(name)
                    .is_some_and(|before| before.is_empty() || before.ends_with('/'))
            };
            if let Some((name, owner)) = owners.iter().find(|(name, _)| names(name))
                && !path.starts_with(&format!("{owner}/src/"))
            {
                errors.insert(format!(
                    "{path}: `{name}` is named by `{owner}`; take the name from there and do not spell it again"
                ));
            }
        }
    }
    errors.into_iter().collect()
}

pub(crate) fn check_app_unsafe(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if (src.starts_with(repo_root.join("apps")) || src.starts_with(repo_root.join("libs")))
            && src.is_dir()
            && let Err(err) = read_rust_sources(repo_root, &src, &mut files)
        {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    errors.extend(app_unsafe_errors(&files, APP_UNSAFE_FILES));
}

fn app_unsafe_errors(files: &[(String, String)], allowed: &[(&str, &str)]) -> Vec<String> {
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
    for path in &holds_unsafe {
        if !allowed.iter().any(|(file, _)| file == path) {
            errors.push(format!(
                "{path}: the apps and the libraries hold `unsafe` code only in the files APP_UNSAFE_FILES names; use a safe call from `rustix` or a library of ours, or name the file there with the reason"
            ));
        }
    }
    for (file, reason) in allowed {
        if !holds_unsafe.contains(file) {
            errors.push(format!(
                "APP_UNSAFE_FILES lists `{file}`, kept because \"{reason}\", but it holds no `unsafe` code now: remove the entry"
            ));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn an_app_holds_unsafe_code_only_in_the_files_named_for_it() {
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
        assert_eq!(app_unsafe_errors(&files, &named), Vec::<String>::new());

        let errors = app_unsafe_errors(&files, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("apps/viewer/src/pdf.rs: the apps and the libraries hold `unsafe` code only"),
            "{errors:?}"
        );

        let stale = [named[0], ("apps/viewer/src/page.rs", "it once mapped a file")];
        let errors = app_unsafe_errors(&files, &stale);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("`apps/viewer/src/page.rs`") && errors[0].contains("remove the entry"),
            "{errors:?}"
        );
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
        assert_eq!(app_unsafe_errors(&declared_for_tests, &[]), Vec::<String>::new());
        assert_eq!(
            settings_file_name_errors(&declared_for_tests, &names),
            Vec::<String>::new()
        );
        assert_eq!(phrase_errors(&declared_for_tests, &phrases), Vec::<String>::new());

        let declared_for_every_build = files("mod tree_tests;\nmod tests;\n");
        for errors in [
            app_unsafe_errors(&declared_for_every_build, &[]),
            settings_file_name_errors(&declared_for_every_build, &names),
            phrase_errors(&declared_for_every_build, &phrases),
        ] {
            assert_eq!(errors.len(), 2, "{errors:?}");
            assert!(errors[0].starts_with("apps/shell/src/tests.rs: "), "{errors:?}");
            assert!(errors[1].starts_with("apps/shell/src/tree_tests.rs: "), "{errors:?}");
        }
    }
}
