use super::super::entries::Ignores;
use super::rules::{Found, Within, find};
use super::{CopyExclusion, File, MAX_PATH, Path, PathBuf, Progress, Result};
use rustix::fs::Dir;
use serde_json::Value;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Component;

const MAX_NAME: usize = 255;

/// Every text in `value`, at any depth, without the names of its fields.
pub fn texts_in(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(items) => items.iter().flat_map(texts_in).collect(),
        Value::Object(fields) => fields.values().flat_map(texts_in).collect(),
        _ => Vec::new(),
    }
}

fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        let next = chars.clone().next();
        let escapes = quote.is_none() || quote == Some('"') && next.is_some_and(|c| "\"\\$`".contains(c));
        let ends_word = c.is_whitespace() || c.is_control() || ";&|()<>[]{},`".contains(c);
        match c {
            '\\' if escapes => word.extend(chars.next()),
            _ if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            _ if quote.is_none() && ends_word => words.push(std::mem::take(&mut word)),
            _ => word.push(c),
        }
    }
    words.push(word);
    words
}

fn path(text: &str) -> Option<PathBuf> {
    if text.len() > MAX_PATH || text.starts_with('/') || text.contains('\0') {
        return None;
    }
    let parts = Path::new(text).components().filter(|part| *part != Component::CurDir);
    let path: PathBuf = parts.collect();
    let is_usable = !path.as_os_str().is_empty() && path.iter().all(|name| name.len() <= MAX_NAME);
    is_usable.then_some(path)
}

pub(super) fn paths_in(text: &str) -> BTreeSet<PathBuf> {
    let inner = |c: char| "=:,@$".contains(c);
    let mut paths = BTreeSet::new();
    let mut left: Vec<String> = text.lines().map(str::to_owned).collect();
    while let Some(text) = left.pop() {
        let starts = text.match_indices(|c| c == '/' || inner(c)).map(|(at, _)| at + 1);
        for rest in [0].into_iter().chain(starts).map(|at| &text[at..]) {
            paths.extend(path(rest));
            paths.extend(rest.split(inner).next().and_then(path));
        }
        left.extend(
            words(&text)
                .into_iter()
                .filter(|word| !word.is_empty() && *word != text),
        );
    }
    paths
}

pub(super) struct Taken {
    pub(super) path: PathBuf,
    pub(super) left_out: Option<CopyExclusion>,
}

pub(super) fn taken(root: &File, names: &BTreeSet<PathBuf>, progress: &mut Progress<'_>) -> Result<Vec<Taken>> {
    let mut ignores = Ignores::default();
    if let Some(rules) = &progress.info_exclude
        && progress.knows_tracked
    {
        ignores.add(Path::new(""), rules)?;
    }
    let mut walk = Walk {
        ignores,
        progress,
        found: Vec::new(),
    };
    for name in names {
        let parts: Vec<_> = name.iter().collect();
        walk.folder(root, Path::new(""), &parts, None)?;
    }
    Ok(walk.found)
}

struct Walk<'w, 'p> {
    ignores: Ignores,
    progress: &'w mut Progress<'p>,
    found: Vec<Taken>,
}

impl Walk<'_, '_> {
    fn folder(&mut self, dir: &File, at: &Path, only: &[&OsStr], hidden: Option<CopyExclusion>) -> Result<()> {
        let within = Within {
            device: dir.metadata()?.dev(),
            hidden,
        };
        if let Some(watch) = &mut self.progress.watch {
            watch.ignores(dir)?;
            if let Some(name) = only.first() {
                watch.named(dir, name)?;
            } else {
                watch.all(dir)?;
            }
        }
        let previous = self.ignores.stack.len();
        if self.progress.knows_tracked {
            self.ignores.read(dir, at)?;
        }
        let (names, below) = match only.split_first() {
            Some((name, below)) => (BTreeSet::from([(*name).to_owned()]), below),
            None => (names_in(dir)?, only),
        };
        for name in names {
            let path = at.join(&name);
            self.progress.visit(&path)?;
            let mut entry = find(self.progress, &self.ignores, dir, &path, within)?;
            if only.is_empty()
                && matches!(entry, Found::Unusable(CopyExclusion::Link))
                && let Some(watch) = &mut self.progress.watch
            {
                watch.named(dir, &name)?;
                entry = find(self.progress, &self.ignores, dir, &path, within)?;
            }
            match entry {
                Found::Gone => {}
                Found::Named(why) | Found::Unusable(why) => self.found.push(Taken {
                    path,
                    left_out: Some(why),
                }),
                Found::Folder(child, hidden) => self.folder(&child, &path, below, hidden)?,
                Found::File(..) => self.found.push(Taken { path, left_out: None }),
            }
        }
        self.ignores.stack.truncate(previous);
        Ok(())
    }
}

pub(super) fn names_in(dir: &File) -> Result<BTreeSet<OsString>> {
    let mut names = BTreeSet::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name != "." && name != ".." {
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::project::copies) fn quoted(path: &str, style: usize) -> String {
        let escaped = |special: &str| {
            let chars = path.chars();
            let escape = |c| [special.contains(c).then_some('\\'), Some(c)];
            chars.flat_map(escape).flatten().collect::<String>()
        };
        match style {
            0 => format!("'{}'", path.replace('\'', "'\\''")),
            1 => format!("\"{}\"", escaped("\"\\$`")),
            2 => escaped(" \"'\\$`;&|()<>[]{},*?~#=!"),
            _ => format!(
                "sh -c {}",
                quoted(&format!("exec {}", quoted(path, style - 3)), style % 2)
            ),
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig { failure_persistence: None, ..Default::default() })]

        #[test]
        fn a_file_that_a_command_names_is_found_however_the_shell_is_told_its_name(
            parts in proptest::collection::vec("[a-z\u{e9} '\"$&;,()=@:\\\\{}\\[\\]_-]{0,8}[a-z]", 1..4),
            before in 0..11usize,
            style in 0..9usize,
            tail in "( [ -~]{0,12}|[;&|)>].{0,8})?",
        ) {
            let file = parts.join("/");
            let before = [
                "", "./", "sh $CLAUDE_PROJECT_DIR/", "\"$CLAUDE_PROJECT_DIR\"/", "\"${CLAUDE_PROJECT_DIR:-.}\"/",
                "cd /home/person/proj && ./", "exec $(git rev-parse --show-toplevel)/", "RULES=~/proj/", "/home/a\\ b/",
                "node --require=./", "\"$(dirname \"$0\")\"/",
            ][before];
            let (before, style) = if style > 2 { ("", style) } else { (before, style) };
            let command = format!("{before}{}{tail}", quoted(&file, style));
            proptest::prop_assert!(paths_in(&command).contains(Path::new(&file)), "{}", command);
        }
    }

    #[test]
    fn a_name_is_read_as_the_shell_reads_it() {
        let names = [
            "one two",
            "it's",
            "a\"b",
            "a\\b",
            "$HOME",
            "`id`",
            "a;b&(c)",
            "{a,b}[1]*?",
            "#x",
            "~",
            "!",
        ];
        for style in 0..3 {
            let line: Vec<_> = names.iter().map(|name| quoted(name, style)).collect();
            let line = line.join(" ");
            let said = std::process::Command::new("/bin/sh")
                .args(["-c", &format!("printf '%s\\n' {line}")])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(said.stdout).unwrap().lines().collect::<Vec<_>>(),
                names
            );
            assert_eq!(words(&line), names, "{line}");
        }
    }

    #[test]
    fn a_command_names_no_absolute_path_and_none_that_no_file_can_have() {
        let long = "x".repeat(MAX_NAME + 1);
        let command = format!("a/../../b /etc/c {long}/d . ./ / \0 e");
        let found: Vec<_> = paths_in(&command)
            .into_iter()
            .filter(|path| !path.iter().any(|name| name == command.as_str()))
            .collect();
        for path in ["a/../../b", "../../b", "../b", "b", "etc/c", "c", "d", "e"] {
            assert!(found.contains(&path.into()), "{path} {found:?}");
        }
        for path in &found {
            let name = path.to_str().unwrap();
            assert!(
                !name.is_empty() && !name.starts_with('/') && !name.contains('\0'),
                "{name}"
            );
            assert!(path.iter().all(|part| part.len() <= MAX_NAME && part != "."), "{name}");
        }
    }
}
