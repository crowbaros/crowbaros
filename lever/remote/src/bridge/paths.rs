// SPDX-License-Identifier: MIT

use std::{cmp::Reverse, path::Path};

const COMMANDS: [&str; 5] = ["compact", "context", "fast", "limits", "plan"];

/// The message with folders in the home named from the home, or `plain` when it
/// may name another path from the root. A path can hold spaces and quotes, so
/// nothing tells where one ends, and the whole message goes.
pub(super) fn from_home(message: &str, home: &Path, plain: &str) -> String {
    let real = home.canonicalize().unwrap_or_default();
    let mut homes: Vec<_> = [real.to_str(), home.to_str()]
        .into_iter()
        .flatten()
        .map(|home| home.trim_end_matches('/'))
        .filter(|home| !home.is_empty())
        .collect();
    homes.sort_by_key(|home| Reverse(home.len()));
    let mut shown = String::with_capacity(message.len());
    let mut rest = message;
    let mut commands = false;
    while let Some(at) = rest.find('/') {
        shown.push_str(&rest[..at]);
        let path = &rest[at..];
        let below = homes.iter().find_map(|home| path.strip_prefix(home)?.strip_prefix('/'));
        let kept = if command(&shown, path) {
            commands = true;
            1
        } else if commands {
            return plain.to_owned();
        } else if let Some(below) = below {
            shown.push_str("~/");
            rest = below;
            continue;
        } else if web(&shown, path) {
            2
        } else if relative(&shown) {
            1
        } else {
            return plain.to_owned();
        };
        shown.push_str(&path[..kept]);
        rest = &path[kept..];
    }
    shown.push_str(rest);
    shown
}

fn command(before: &str, path: &str) -> bool {
    let starts = |c: char| c.is_whitespace() || "'\"`“‘(".contains(c);
    let word = path[1..].split(|c: char| !c.is_ascii_alphanumeric()).next();
    word.is_some_and(|word| {
        let after = path[1 + word.len()..].trim_start_matches(|c| "'\"`”’).,;:!?".contains(c));
        COMMANDS.contains(&word)
            && (before.is_empty() || before.ends_with(starts))
            && (after.is_empty() || after.starts_with(char::is_whitespace))
    })
}

fn web(before: &str, path: &str) -> bool {
    ["http:", "https:"].iter().any(|kind| before.ends_with(kind))
        && path
            .strip_prefix("//")
            .is_some_and(|host| host.starts_with(char::is_alphanumeric))
}

fn relative(before: &str) -> bool {
    let start = before.trim_end_matches(|c: char| c.is_alphanumeric() || "~._-".contains(c));
    let name = &before[start.len()..];
    start.ends_with('/')
        || matches!(name, "~" | "." | "..")
        || name.contains(char::is_alphanumeric)
            && !name.starts_with('-')
            && !name.ends_with('.')
            && !start.ends_with('\\')
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const PLAIN: &str = "Plain.";
    const HOME: &str = "/Qz home/ann";

    fn opening() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "", "'", "\"", "“", "‘", "`", "(", "<", "[", "cwd=", "in:", "—", "-I", "_", "**",
        ])
    }

    fn closing() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "", "'", "\"", "”", "’", "`", ")", ">", "]", ".", ",", ": no", "…", "?",
        ])
    }

    fn words() -> impl Strategy<Value = String> {
        let word = prop::sample::select(vec![
            "and/or",
            "1/2",
            "https://example.org/a/b.html?c=1",
            "http://localhost:80/a",
            "src/main.rs",
            "../a",
            "./b",
            "~/c",
            "~/.",
            "Could not open",
            "Größe/数",
            "50%",
            "it’s",
            "-",
            "/fast",
            "src//d",
            "a-b/c_d/",
        ]);
        prop::collection::vec(word, 0..4).prop_map(|words| words.join(" "))
    }

    fn sentence(paths: impl Strategy<Value = (String, String)>) -> impl Strategy<Value = (String, String)> {
        let part = (words(), opening(), paths, closing());
        (prop::collection::vec(part, 1..4), words()).prop_map(|(parts, end)| {
            let whole = |shown: bool| {
                let part = |(before, open, (path, name), close): &(String, &str, (String, String), &str)| {
                    [before, " ", open, if shown { name } else { path }, close, " "].concat()
                };
                parts.iter().map(part).chain([end.clone()]).collect::<String>()
            };
            (whole(false), whole(true))
        })
    }

    fn elsewhere() -> impl Strategy<Value = String> {
        let below = prop::collection::vec("[^/]{1,12}", 0..4).prop_map(|names| names.join("/"));
        let top = prop::sample::select(vec![
            "/",
            "//",
            "/Qz",
            "/Qz home/",
            "/Qz home/anna/",
            "/Qz home/ann-old/",
            "/Qz home/ann b/",
            "/Qz home/ann",
            "file:///Qz/",
            "file://host/Qz/",
            "file:/Qz/",
            "file:///Qz home/ann/",
            "https:///Qz/",
        ]);
        (top, below).prop_map(|(top, below)| match top {
            "/Qz home/ann" => top.to_owned(),
            _ => format!("{top}{below}"),
        })
    }

    fn ambiguous(said: &str) -> bool {
        said.split_once("/fast")
            .is_some_and(|(_, after)| after.replace("/fast", "").contains('/'))
    }

    proptest! {
        #[test]
        fn a_message_with_a_path_outside_the_home_is_replaced_whole(
            (said, _) in sentence(elsewhere().prop_map(|path| (path, String::new())))
        ) {
            prop_assert_eq!(from_home(&said, Path::new(HOME), PLAIN), PLAIN, "{}", said);
        }

        #[test]
        fn a_folder_in_the_home_is_named_from_the_home_and_other_words_stay(
            (said, shown) in sentence(
                prop::collection::vec("[a-zé数]{1,4}([ '’._-][a-zé0-9]{1,4}){0,2}", 1..4)
                    .prop_map(|names| names.join("/"))
                    .prop_map(|path| (format!("{HOME}/{path}"), format!("~/{path}")))
            )
        ) {
            let wanted = if ambiguous(&said) { PLAIN } else { &shown };
            prop_assert_eq!(from_home(&said, Path::new(HOME), PLAIN), wanted, "{}", said);
        }

        #[test]
        fn words_with_no_path_from_the_root_stay(text in words()) {
            let shown = from_home(&text, Path::new(HOME), PLAIN);
            let wanted = if ambiguous(&text) { PLAIN } else { &text };
            prop_assert_eq!(shown, wanted);
        }
    }

    #[test]
    fn the_sentences_lever_says_read_well_without_the_path() {
        for (said, shown) in [
            ("Could not find /srv/My Work/b. Check its location.", PLAIN),
            (
                "Could not find /home/ann/My Work/b. Check its location.",
                "Could not find ~/My Work/b. Check its location.",
            ),
            ("Could not read the folder /home/anna. Permission denied.", PLAIN),
            ("/home/ann/a is not a folder.", "~/a is not a folder."),
            (
                "Attached document '/home/ann/Ann's/a b.txt' was not found.",
                "Attached document '~/Ann's/a b.txt' was not found.",
            ),
            ("Harness instance 'Codex' is not installed (/usr/bin/codex).", PLAIN),
            ("Files in /home/ann/a and /opt/b kept changing.", PLAIN),
            (
                "Folder must be an absolute path or start with ~/.",
                "Folder must be an absolute path or start with ~/.",
            ),
            ("Use /fast on or /fast off.", "Use /fast on or /fast off."),
            ("Run “/compact”.", "Run “/compact”."),
            ("/fast disk/a is not a folder.", PLAIN),
            ("/plan/a is not a folder.", PLAIN),
            ("/planning is not a folder.", PLAIN),
            ("Choose a folder other than /.", PLAIN),
            ("Choose a folder other than /", PLAIN),
            ("Stopped./etc/a", PLAIN),
            (r"Failed:\n/etc/a", PLAIN),
        ] {
            assert_eq!(from_home(said, Path::new("/home/ann"), PLAIN), shown, "{said}");
        }
    }

    #[test]
    fn a_home_behind_a_link_is_known_by_both_names() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap().join("ann");
        let link = dir.path().canonicalize().unwrap().join("link");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        for home in [&real, &link] {
            let said = format!("Could not open {}/a.", home.display());
            assert_eq!(from_home(&said, &link, PLAIN), "Could not open ~/a.");
        }
        for home in ["", "/", "/missing"] {
            assert_eq!(from_home("Could not open /a/b.", Path::new(home), PLAIN), PLAIN);
        }
    }
}
