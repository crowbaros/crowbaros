// SPDX-License-Identifier: MIT
//! What a part keeps is its own: the fields of the type that holds a
//! part's state are named by the part alone, and every other part asks it
//! through its methods.
//!
//! A part is a module directly inside a directory: one file
//! (`compositor/src/model/lock.rs`), or one folder with the files inside it
//! (`lever/src/service/instances/`). The compiler lets a field be named in
//! the module that declares its struct and in the modules inside that one,
//! and wherever else the field's visibility says. So a field stays inside
//! its part where it is declared:
//!
//! - with no visibility, or `pub(self)` or `pub(in self)`: it is named in
//!   the file that declares the struct and the modules under it;
//! - in a part that is a folder, by a file below the folder's own, with
//!   `pub(super)` or `pub(in super::…)` that goes up no further than the
//!   folder's own module (`pub(super)` in `waits/coordinator.rs` reaches
//!   `waits`, and in `waits/mod.rs` or in `lock.rs` it reaches every part);
//! - with `pub(in crate::…)` that names the part's module or one inside it.
//!
//! `pub`, `pub(crate)`, and anything that reaches a module above the part
//! open the field to the other parts. A struct declared in the directory's
//! own file is in no part: its fields are named by every module inside the
//! directory.

use std::{collections::BTreeSet, path::Path};

use crate::source::{Token, group_end, read_code, read_sources, spells};

/// The types that hold a part's state, each as the directory its part is
/// directly inside, its name, and why what it keeps is its own. Every field
/// of each stays inside its part, as the module's documentation says, so a
/// field made private cannot be opened again.
const PART_STATE: &[(&str, &str, &str)] = &[
    (
        "apps/shell/src/agent",
        "AgentState",
        "the shell's threads, active turn, mark, Model and mode picks, and share state are updated together from Lever events and drawer actions so the drawer and mark stay in step",
    ),
    (
        "compositor/src/model",
        "Agent",
        "which output the Agent was summoned on, whether it awaits the keyboard, and what held focus before it are updated together on summon, focus, and unfocus",
    ),
    (
        "compositor/src/model",
        "AgentInput",
        "per-thread virtual devices, window ownership, focus holders, input serials, paced ops, and the global stop latch stay together so stop, lock, and step-in release every held key and button",
    ),
    (
        "compositor/src/model",
        "AgentOpsState",
        "which clients watch context and ops, which holds each was told of, and the hold timer stay in step so a hold is ended once when a watcher or window goes",
    ),
    (
        "compositor/src/model",
        "AgentWorkspaces",
        "the Agent's workspaces, their unique IDs, and which one the person is visiting are kept together so no visit names a workspace that is gone",
    ),
    (
        "compositor/src/model",
        "Asks",
        "who is asked, in what order, and how long the person has looked decide whether root runs an act; a field changed from outside could answer an ask the person never saw",
    ),
    (
        "compositor/src/model",
        "Captures",
        "foreign toplevel lists, capture sources, sessions, frames, stream timers, and frame counters stay in step so stopped sessions cancel timers and drop outlines cleanly",
    ),
    (
        "compositor/src/model",
        "Clipboard",
        "who keeps clipboard history, its bounded items, and any selection capture with its fd and timer stay together so history clears and timers cancel when the owner leaves",
    ),
    (
        "compositor/src/model",
        "Controls",
        "the shell and unlock-authority listeners, their connections, and connection IDs are tracked together so peer counts and output queues stay accurate",
    ),
    (
        "compositor/src/model",
        "DataDevices",
        "data sources, offers, the current selection, and any active drag stay in step with their allocating counters and client cleanup",
    ),
    (
        "compositor/src/model",
        "HumanHolds",
        "which app processes have active human presses and quiet deadlines decide when Agent input is held; only the person's own presses and releases may change them",
    ),
    (
        "compositor/src/model",
        "Lock",
        "whether the session is locked, and since which draw, decide what input and what pixels leave Fulcrum; only the lock's own steps may say it is open",
    ),
    (
        "compositor/src/model",
        "Redraws",
        "which outputs and hidden workspaces are due a draw is kept in step with the timers that pace them; a draw queued or dropped from outside leaves a timer with nothing to do or a frame never drawn",
    ),
    (
        "compositor/src/model",
        "Seat",
        "the human keyboard, focus history, held keys and buttons, withheld shortcuts, and pointer state are updated together so input grabs and releases never get out of sync",
    ),
    (
        "compositor/src/model",
        "Shares",
        "what the person has let the Agent see, once or always, and under which session of the Agent, is the grant itself; only the steps that record the person's yes may add one",
    ),
    (
        "compositor/src/model",
        "ThreadSockets",
        "the per-thread Wayland socket directory, allowed peer UID, and live thread sockets stay together so stale sockets are cleaned up and no thread socket outlives its owner",
    ),
    (
        "compositor/src/model",
        "Trees",
        "which windows are watched, who reads each, and what is staged are bounded together; a tree changed from outside escapes the bounds and the refusals",
    ),
    (
        "compositor/src/model",
        "VirtualInput",
        "the keys and buttons a thread's devices hold down, and the events queued behind the pace, are released and dropped with their owner; an entry added from outside is never released",
    ),
    (
        "compositor/src/model",
        "WindowActionsState",
        "whether the person is typing, and until when a starting app may not take their keyboard, decide where focus goes; only the keys the person presses may say so",
    ),
    (
        "lever/src/service",
        "FulcrumLink",
        "Lever's Wayland connection to Fulcrum and the count of times it was made are kept and changed by the link alone",
    ),
    (
        "lever/src/service",
        "PeerState",
        "the connected peers, what is kept to send them, and which peer a request came from are changed by the dispatch alone",
    ),
    (
        "lever/src/service",
        "CaptureCoordinator",
        "the capture jobs on their way and who waits on each are answered once, by the captures alone",
    ),
    (
        "lever/src/service",
        "CatalogState",
        "what each harness offers, and the changes of Model and mode on their way, are changed step by step by the catalog alone",
    ),
    (
        "lever/src/service",
        "DiscoveryCoordinator",
        "which threads' histories are being read, and the resumes and messages held until they are, are handed back once, by the discovery alone",
    ),
    (
        "lever/src/service",
        "HarnessSlots",
        "which harness serves which thread, and how stale each is, is read and changed through a slot alone, so no process is started twice or left behind",
    ),
    (
        "lever/src/service",
        "InstanceCoordinator",
        "the saved instances, their keys, and the probes on their way are changed with the keyring's state, by the instances alone",
    ),
    (
        "lever/src/service",
        "LaterWaits",
        "live waits, their process descriptors, pending wakeups, retry deadlines, and stopped threads are coordinated inside the later-waits part alone",
    ),
    (
        "lever/src/service",
        "McpTools",
        "each thread's MCP auth token and session mapping are issued and cleared together so no tool call crosses threads",
    ),
    (
        "lever/src/service",
        "PendingActions",
        "background OS action workers, their wake pipe, and cancellation flags are tracked together so stopping a turn or dropping the service cancels active workers",
    ),
    (
        "lever/src/service",
        "RootAskCoordinator",
        "pending root acts, their root-helper connections, in-turn deadlines, and wake channel stay together so Stop or drop withdraws every open ask",
    ),
    (
        "lever/src/service",
        "ShareLedger",
        "waiting share cards, queued share payloads, pending audits, and turn fingerprints stay together so raw clipboard or selection text never leaks into SQLite",
    ),
    (
        "lever/src/service",
        "TerminalReadTracker",
        "the terminal read in flight and the ones that wait are answered in order, by the terminal reads alone",
    ),
    (
        "lever/src/service",
        "TitleCoordinator",
        "in-flight title runs, queued asks, and deadlines are scheduled together so at most two runs execute and unwanted runs are discarded cleanly",
    ),
    (
        "lever/src/service",
        "TreeBridgeState",
        "the tree bridge worker handle and its bus factory are started and cleared together on Fulcrum reconnect",
    ),
    (
        "lever/src/service",
        "TurnTracker",
        "active turns, subagents, waiting requests, pending steers, redactors, and desktop-context sequence floors stay in step through the turns part alone",
    ),
    (
        "lever/src/service",
        "WaitCoordinator",
        "which events a thread has seen, and which each wait has taken, are counted together so no event is delivered twice",
    ),
    (
        "lever/src/service",
        "WriteBehindJournal",
        "unsaved turn, subagent, and request endings are queued, retried, and overlaid on reads together so peers never observe stale active state after a SQLite write failure",
    ),
];

/// Types that hold a part's state and still open a field to another part,
/// each as the directory its part is directly inside and its name. A type
/// here is checked as one of [`PART_STATE`] is, and must fail: one whose
/// every field stays inside its part moves to [`PART_STATE`], so the list
/// can only shrink.
const PART_STATE_STILL_OPEN: &[(&str, &str)] = &[];

pub(crate) fn check_part_state(repo_root: &Path, errors: &mut Vec<String>) {
    let directories: BTreeSet<&str> = PART_STATE
        .iter()
        .map(|(dir, ..)| *dir)
        .chain(PART_STATE_STILL_OPEN.iter().map(|(dir, _)| *dir))
        .collect();
    let sources: BTreeSet<&str> = directories.iter().map(|dir| crate_source(dir)).collect();
    let mut files = Vec::new();
    for src in sources {
        match read_sources(repo_root, &repo_root.join(src)) {
            Ok(read) => files.extend(read),
            Err(err) => errors.push(err),
        }
    }
    errors.extend(part_state_errors(&files, PART_STATE, PART_STATE_STILL_OPEN));
}

/// The directory of a crate's sources that holds `dir`: `dir` up to its
/// `src`.
fn crate_source(dir: &str) -> &str {
    if dir.ends_with("/src") {
        return dir;
    }
    dir.find("/src/").map_or(dir, |at| &dir[..at + "/src".len()])
}

/// How far a field's visibility lets it be named.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reach {
    /// The module that declares the struct, and no module above it.
    Own,
    /// The module this many levels above the one that declares the struct.
    Up(usize),
    /// The module at this path from the crate's root.
    In(Vec<String>),
    /// The whole crate, or every crate: the visibility as it is written.
    Wide(String),
}

/// A field of a struct: its name, or its place where it has none, with its
/// visibility as it is written and how far that reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    name: String,
    written: String,
    reach: Reach,
}

/// How far the visibility `tokens` reaches: the tokens before a field's
/// name, after its attributes.
fn reach_of(tokens: &[Token]) -> (String, Reach) {
    let words: Vec<&str> = tokens
        .iter()
        .map(|token| match token {
            Token::Ident(word) => word.as_str(),
            Token::PathSep => "::",
            Token::Punct('(') => "(",
            Token::Punct(')') => ")",
            _ => "?",
        })
        .collect();
    let mut written = String::new();
    for (index, word) in words.iter().enumerate() {
        written.push_str(word);
        if *word == "in" && index > 0 && words[index - 1] == "(" {
            written.push(' ');
        }
    }
    let reach = match words.as_slice() {
        [] => Reach::Own,
        ["pub", "(", "self", ")"] | ["pub", "(", "in", "self", ")"] => Reach::Own,
        ["pub", "(", "super", ")"] => Reach::Up(1),
        ["pub", "(", "in", path @ .., ")"] => {
            let names: Vec<&str> = path.iter().copied().step_by(2).collect();
            let joined = path.iter().skip(1).step_by(2).all(|word| *word == "::") && path.len() % 2 == 1;
            match names.as_slice() {
                [_, ..] if joined && names.iter().all(|name| *name == "super") => Reach::Up(names.len()),
                ["crate", inside @ ..]
                    if joined && inside.iter().all(|name| !matches!(*name, "super" | "self" | "?")) =>
                {
                    Reach::In(inside.iter().map(|name| (*name).to_owned()).collect())
                }
                _ => Reach::Wide(written.clone()),
            }
        }
        _ => Reach::Wide(written.clone()),
    };
    (written, reach)
}

/// The index after the list of types that opens at `at`, or `at` where none
/// does.
fn after_types(tokens: &[Token], at: usize) -> usize {
    if tokens.get(at) != Some(&Token::Punct('<')) {
        return at;
    }
    let mut depth = 0_usize;
    let mut index = at;
    while let Some(token) = tokens.get(index) {
        match token {
            Token::Punct('(' | '[' | '{') => {
                index = group_end(tokens, index).max(index + 1);
                continue;
            }
            Token::Punct('<') => depth += 1,
            Token::Punct('>') if tokens[index - 1] == Token::Punct('-') => {}
            Token::Punct('>') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    tokens.len()
}

/// The parts of `tokens` between the commas that are in no group and in no
/// list of types, each as where it starts and ends.
fn between_commas(tokens: &[Token]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut at = 0;
    let mut angles = 0_usize;
    while at < tokens.len() {
        match tokens[at] {
            Token::Punct('(' | '[' | '{') => {
                at = group_end(tokens, at).max(at + 1);
                continue;
            }
            Token::Punct('<') => angles += 1,
            Token::Punct('>') if at > 0 && tokens[at - 1] != Token::Punct('-') => angles = angles.saturating_sub(1),
            Token::Punct(',') if angles == 0 => {
                parts.push((start, at));
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    parts.push((start, tokens.len()));
    parts.retain(|(from, to)| from < to);
    parts
}

/// The tokens of `field` after the attributes written before it.
fn without_attributes(mut field: &[Token]) -> &[Token] {
    while spells(field, &["#", "["]) {
        field = &field[group_end(field, 1).min(field.len())..];
    }
    field
}

/// The fields of the struct `type_name` that `tokens` declare, or none
/// where they declare no struct of that name. A struct with no fields has
/// an empty list.
fn declared_fields(tokens: &[Token], type_name: &str) -> Option<Vec<Field>> {
    let at = (0..tokens.len()).find(|&index| spells(&tokens[index..], &["struct", type_name]))?;
    let mut index = after_types(tokens, at + 2);
    if tokens.get(index) == Some(&Token::Punct('(')) {
        let inside = &tokens[index + 1..group_end(tokens, index).saturating_sub(1).max(index + 1)];
        let fields = between_commas(inside)
            .into_iter()
            .enumerate()
            .map(|(place, (from, to))| {
                let field = without_attributes(&inside[from..to]);
                let visibility = match field {
                    [Token::Ident(word), Token::Punct('('), ..] if word == "pub" => &field[..group_end(field, 1)],
                    [Token::Ident(word), ..] if word == "pub" => &field[..1],
                    _ => &field[..0],
                };
                let (written, reach) = reach_of(visibility);
                Field {
                    name: place.to_string(),
                    written,
                    reach,
                }
            })
            .collect();
        return Some(fields);
    }
    while let Some(token) = tokens.get(index) {
        match token {
            Token::Punct('{') => break,
            Token::Punct('(' | '[') => index = group_end(tokens, index).max(index + 1),
            Token::Punct(';' | ')' | ']' | '}') => return Some(Vec::new()),
            _ => index += 1,
        }
    }
    let inside = tokens.get(index + 1..group_end(tokens, index).saturating_sub(1).max(index + 1))?;
    let fields = between_commas(inside)
        .into_iter()
        .filter_map(|(from, to)| {
            let field = without_attributes(&inside[from..to]);
            let colon = field.iter().position(|token| *token == Token::Punct(':'))?;
            let (Token::Ident(name), visibility) = (field.get(colon.checked_sub(1)?)?, &field[..colon - 1]) else {
                return None;
            };
            let (written, reach) = reach_of(visibility);
            Some(Field {
                name: name.clone(),
                written,
                reach,
            })
        })
        .collect();
    Some(fields)
}

/// The modules from the crate's root to `dir`: what follows its `src`.
fn modules_to(dir: &str) -> Vec<&str> {
    let inside = dir
        .strip_prefix(crate_source(dir))
        .unwrap_or_default()
        .trim_matches('/');
    inside.split('/').filter(|part| !part.is_empty()).collect()
}

/// What is wrong with how the struct `type_name`, whose part is directly
/// inside `dir`, keeps its fields, among the sources `files`: that no file
/// under `dir` declares it, or two do, or the directory's own file does, or
/// each field that reaches outside its part.
fn open_fields(files: &[(String, String)], dir: &str, type_name: &str) -> Result<Vec<String>, String> {
    let under = format!("{dir}/");
    let mut declared = Vec::new();
    for file in read_code(files) {
        if file.test_only || !file.path.starts_with(&under) {
            continue;
        }
        if let Some(fields) = declared_fields(&file.code, type_name) {
            declared.push((file.path.as_str(), fields));
        }
    }
    let (path, fields) = match declared.as_slice() {
        [one] => one,
        [] => return Err(format!("no file under `{dir}` declares a struct `{type_name}`")),
        several => {
            return Err(format!(
                "`{type_name}` is declared in {}",
                several
                    .iter()
                    .map(|(path, _)| format!("`{path}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ));
        }
    };
    let mut modules: Vec<&str> = path[under.len()..].trim_end_matches(".rs").split('/').collect();
    if modules.last() == Some(&"mod") {
        modules.pop();
    }
    let Some((part, below)) = modules.split_first() else {
        return Err(format!(
            "`{type_name}` is declared in `{path}`, the own file of `{dir}`, so every module inside the directory names its fields: declare it in a module of its own"
        ));
    };
    let part_modules: Vec<&str> = modules_to(dir).into_iter().chain([*part]).collect();
    let mut open = Vec::new();
    for field in fields {
        let stays = match &field.reach {
            Reach::Own => true,
            Reach::Up(levels) => *levels <= below.len(),
            Reach::In(modules) => {
                modules.len() >= part_modules.len() && modules.iter().zip(&part_modules).all(|(a, b)| a == b)
            }
            Reach::Wide(_) => false,
        };
        if !stays {
            open.push(format!(
                "{path}: `{type_name}` keeps `{}` as `{}`, which lets a module outside `{dir}/{part}` name it: what a part keeps is its own, so keep the field to the part and give the others a method",
                field.name, field.written
            ));
        }
    }
    Ok(open)
}

/// The errors for each type of `closed` that opens a field or is not
/// declared as a part's own, for each row that gives no reason, and for
/// each type of `still_open` that keeps every field to its part now or is
/// not declared.
fn part_state_errors(
    files: &[(String, String)],
    closed: &[(&str, &str, &str)],
    still_open: &[(&str, &str)],
) -> Vec<String> {
    let mut errors = Vec::new();
    for (dir, type_name, why) in closed {
        if why.trim().is_empty() {
            errors.push(format!(
                "PART_STATE lists `{type_name}` in `{dir}` with no reason: say why what it keeps is its own"
            ));
        }
        match open_fields(files, dir, type_name) {
            Ok(open) => errors.extend(open),
            Err(err) => errors.push(format!("PART_STATE lists `{type_name}` in `{dir}`, but {err}")),
        }
    }
    for (dir, type_name) in still_open {
        match open_fields(files, dir, type_name) {
            Ok(open) if open.is_empty() => errors.push(format!(
                "PART_STATE_STILL_OPEN lists `{type_name}` in `{dir}`, and every field of it stays inside its part now: move it to PART_STATE, with why what it keeps is its own"
            )),
            Ok(_) => {}
            Err(err) => errors.push(format!(
                "PART_STATE_STILL_OPEN lists `{type_name}` in `{dir}`, but {err}"
            )),
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::code_tokens;

    fn sources(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files
            .iter()
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect()
    }

    fn fields(source: &str, type_name: &str) -> Vec<(String, String, Reach)> {
        declared_fields(&code_tokens(source), type_name)
            .unwrap()
            .into_iter()
            .map(|field| (field.name, field.written, field.reach))
            .collect()
    }

    fn field(name: &str, written: &str, reach: Reach) -> (String, String, Reach) {
        (name.to_owned(), written.to_owned(), reach)
    }

    #[test]
    fn each_form_of_visibility_is_read_for_how_far_it_reaches() {
        let source = concat!(
            "pub(crate) struct Lock<'a, T: Into<Vec<u8>>>\nwhere\n    T: Fn(u8) -> bool,\n{\n",
            "    locked: bool,\n",
            "    /// Since which draw.\n",
            "    #[serde(default)]\n",
            "    pub(self) since: Vec<(u64, u64)>,\n",
            "    pub(in self) timer: Option<TimerId>,\n",
            "    pub(super) idle_after: HashMap<u64, Option<Duration>>,\n",
            "    pub(in super::super) last_input: &'a T,\n",
            "    pub(in crate::model::lock) wake: Box<dyn Fn(u8, u8) -> bool>,\n",
            "    pub(crate) outputs: BTreeMap<u64, Rect>,\n",
            "    pub open: bool,\n",
            "    pub(in crate) shown: bool,\n",
            "    pub(in self::inner) odd: bool,\n",
            "}\n",
            "struct Other { pub locked: bool }\n",
        );
        assert_eq!(
            fields(source, "Lock"),
            [
                field("locked", "", Reach::Own),
                field("since", "pub(self)", Reach::Own),
                field("timer", "pub(in self)", Reach::Own),
                field("idle_after", "pub(super)", Reach::Up(1)),
                field("last_input", "pub(in super::super)", Reach::Up(2)),
                field(
                    "wake",
                    "pub(in crate::model::lock)",
                    Reach::In(vec!["model".to_owned(), "lock".to_owned()])
                ),
                field("outputs", "pub(crate)", Reach::Wide("pub(crate)".to_owned())),
                field("open", "pub", Reach::Wide("pub".to_owned())),
                field("shown", "pub(in crate)", Reach::In(Vec::new())),
                field(
                    "odd",
                    "pub(in self::inner)",
                    Reach::Wide("pub(in self::inner)".to_owned())
                ),
            ]
        );
        assert_eq!(
            fields(
                "struct Handle(u64, pub(super) Vec<(u8, u8)>, #[doc(hidden)] pub String);\n",
                "Handle"
            ),
            [
                field("0", "", Reach::Own),
                field("1", "pub(super)", Reach::Up(1)),
                field("2", "pub", Reach::Wide("pub".to_owned())),
            ]
        );
        assert_eq!(fields("struct Marker;\nstruct Empty {}\n", "Marker"), []);
        assert_eq!(fields("struct Marker;\nstruct Empty {}\n", "Empty"), []);
        assert!(
            declared_fields(
                &code_tokens("struct Locked { open: bool }\nenum Lock { Open }\n"),
                "Lock"
            )
            .is_none()
        );
    }

    const WHY: &str = "only the lock's own steps may say it is open";

    fn errors(files: &[(&str, &str)], closed: &[(&str, &str)], still_open: &[(&str, &str)]) -> Vec<String> {
        let closed: Vec<(&str, &str, &str)> = closed.iter().map(|&(dir, name)| (dir, name, WHY)).collect();
        part_state_errors(&sources(files), &closed, still_open)
    }

    #[test]
    fn a_part_that_is_one_file_keeps_its_fields_to_that_file() {
        let model = "compositor/src/model";
        let kept = |fields: &str| {
            format!(
                "pub(crate) struct Lock {{\n{fields}}}\nimpl Lock {{\n    pub(crate) fn is_locked(&self) -> bool {{ self.locked }}\n}}\n"
            )
        };
        let check = |fields: &str| {
            let lock = kept(fields);
            errors(
                &[
                    ("compositor/src/main.rs", "mod model;\n"),
                    ("compositor/src/model/mod.rs", "mod lock;\nmod seat;\n"),
                    ("compositor/src/model/lock.rs", lock.as_str()),
                    (
                        "compositor/src/model/seat.rs",
                        "pub(crate) struct Seat {\n    pub(crate) focus: u64,\n}\n",
                    ),
                ],
                &[(model, "Lock")],
                &[],
            )
        };
        for stays in [
            "    locked: bool,\n    timer: Option<TimerId>,\n",
            "    pub(self) locked: bool,\n",
            "    pub(in self) locked: bool,\n",
            "    pub(in crate::model::lock) locked: bool,\n",
            "    pub(in crate::model::lock::inner) locked: bool,\n",
            "",
        ] {
            assert_eq!(check(stays), Vec::<String>::new(), "{stays}");
        }
        for (opens, written) in [
            ("    pub(super) locked: bool,\n", "pub(super)"),
            ("    pub(in super) locked: bool,\n", "pub(in super)"),
            ("    pub(in super::super) locked: bool,\n", "pub(in super::super)"),
            ("    pub(crate) locked: bool,\n", "pub(crate)"),
            ("    pub locked: bool,\n", "pub"),
            ("    pub(in crate::model) locked: bool,\n", "pub(in crate::model)"),
            (
                "    pub(in crate::model::seat) locked: bool,\n",
                "pub(in crate::model::seat)",
            ),
            ("    pub(in crate) locked: bool,\n", "pub(in crate)"),
        ] {
            assert_eq!(
                check(opens),
                [format!(
                    "compositor/src/model/lock.rs: `Lock` keeps `locked` as `{written}`, which lets a module outside `compositor/src/model/lock` name it: what a part keeps is its own, so keep the field to the part and give the others a method"
                )],
                "{opens}"
            );
        }
        let two = check("    locked: bool,\n    pub(crate) since: u64,\n    pub(super) timer: Option<TimerId>,\n");
        assert_eq!(two.len(), 2, "{two:?}");
        assert!(two[0].contains("keeps `since` as `pub(crate)`") && two[1].contains("keeps `timer` as `pub(super)`"));
    }

    #[test]
    fn a_part_that_is_a_folder_keeps_its_fields_to_that_folder() {
        let service = "lever/src/service";
        let check = |own: &str, coordinator: &str| {
            errors(
                &[
                    ("lever/src/main.rs", "mod service;\n"),
                    ("lever/src/service/mod.rs", "mod waits;\nmod catalog;\n"),
                    ("lever/src/service/waits/mod.rs", own),
                    ("lever/src/service/waits/coordinator.rs", coordinator),
                    (
                        "lever/src/service/waits/spec.rs",
                        "fn seen(waits: &super::coordinator::WaitCoordinator) -> u64 { waits.next_seq }\n",
                    ),
                ],
                &[(service, "WaitCoordinator")],
                &[],
            )
        };
        let own = "mod coordinator;\nmod spec;\n";
        for stays in [
            "pub(in super::super) struct WaitCoordinator {\n    next_seq: u64,\n    pub(super) watchers: Vec<Watcher>,\n    pub(in super) events: Vec<Event>,\n    pub(in crate::service::waits) taken: Vec<u64>,\n}\n",
            "struct WaitCoordinator(u64, pub(super) Vec<Watcher>);\n",
        ] {
            assert_eq!(check(own, stays), Vec::<String>::new(), "{stays}");
        }
        assert_eq!(
            check(
                own,
                "pub(in super::super) struct WaitCoordinator {\n    pub(in super::super) next_seq: u64,\n    pub(crate) watchers: Vec<Watcher>,\n    pub(in crate::service) events: Vec<Event>,\n}\n"
            ),
            [
                "lever/src/service/waits/coordinator.rs: `WaitCoordinator` keeps `next_seq` as `pub(in super::super)`, which lets a module outside `lever/src/service/waits` name it: what a part keeps is its own, so keep the field to the part and give the others a method",
                "lever/src/service/waits/coordinator.rs: `WaitCoordinator` keeps `watchers` as `pub(crate)`, which lets a module outside `lever/src/service/waits` name it: what a part keeps is its own, so keep the field to the part and give the others a method",
                "lever/src/service/waits/coordinator.rs: `WaitCoordinator` keeps `events` as `pub(in crate::service)`, which lets a module outside `lever/src/service/waits` name it: what a part keeps is its own, so keep the field to the part and give the others a method",
            ]
        );
        assert_eq!(
            check(
                "mod spec;\npub(super) struct WaitCoordinator {\n    next_seq: u64,\n    pub(super) watchers: Vec<Watcher>,\n}\n",
                "fn first() {}\n"
            ),
            [
                "lever/src/service/waits/mod.rs: `WaitCoordinator` keeps `watchers` as `pub(super)`, which lets a module outside `lever/src/service/waits` name it: what a part keeps is its own, so keep the field to the part and give the others a method"
            ],
            "from the folder's own file, `pub(super)` reaches every part beside it"
        );
    }

    #[test]
    fn a_type_named_for_its_state_is_declared_once_in_a_part_and_for_a_reason() {
        let files = [
            (
                "lever/src/service/mod.rs",
                "mod catalog;\nmod slots;\n#[cfg(test)]\nmod checks;\npub struct Service {\n    catalog: CatalogState,\n}\n",
            ),
            (
                "lever/src/service/catalog.rs",
                "pub(super) struct CatalogState {\n    by_instance: HashMap<String, Catalog>,\n}\n#[cfg(test)]\nmod tests { struct HarnessSlots { pub slots: u8 } }\n",
            ),
            (
                "lever/src/service/slots.rs",
                "pub(super) struct HarnessSlots {\n    slots: BTreeMap<Key, Harness>,\n}\n",
            ),
            (
                "lever/src/service/checks.rs",
                "struct CatalogState {\n    pub by_instance: u8,\n}\n",
            ),
            (
                "lever/src/acp/mod.rs",
                "pub struct CatalogState {\n    pub open: u8,\n}\n",
            ),
        ];
        let service = "lever/src/service";
        assert_eq!(
            errors(&files, &[(service, "CatalogState"), (service, "HarnessSlots")], &[]),
            Vec::<String>::new(),
            "a struct of the name in test code, or outside the directory, is another"
        );
        assert_eq!(
            errors(
                &files,
                &[
                    (service, "Service"),
                    (service, "TerminalReads"),
                    ("lever/src", "CatalogState")
                ],
                &[]
            ),
            [
                "PART_STATE lists `Service` in `lever/src/service`, but `Service` is declared in `lever/src/service/mod.rs`, the own file of `lever/src/service`, so every module inside the directory names its fields: declare it in a module of its own",
                "PART_STATE lists `TerminalReads` in `lever/src/service`, but no file under `lever/src/service` declares a struct `TerminalReads`",
                "PART_STATE lists `CatalogState` in `lever/src`, but `CatalogState` is declared in `lever/src/service/catalog.rs` and `lever/src/acp/mod.rs`",
            ]
        );
        assert_eq!(
            part_state_errors(&sources(&files), &[(service, "HarnessSlots", " ")], &[]),
            ["PART_STATE lists `HarnessSlots` in `lever/src/service` with no reason: say why what it keeps is its own"]
        );
    }

    #[test]
    fn a_type_still_open_leaves_its_list_once_every_field_stays_inside_its_part() {
        let service = "lever/src/service";
        let files = |fields: &str| {
            vec![
                ("lever/src/service/mod.rs".to_owned(), "mod terminal;\n".to_owned()),
                (
                    "lever/src/service/terminal.rs".to_owned(),
                    format!("pub(super) struct TerminalReadTracker {{\n{fields}}}\n"),
                ),
            ]
        };
        let still_open = [(service, "TerminalReadTracker")];
        let open = files("    pub(super) active: Option<Read>,\n    queued: VecDeque<Read>,\n");
        assert_eq!(part_state_errors(&open, &[], &still_open), Vec::<String>::new());
        assert_eq!(
            part_state_errors(&open, &[(service, "TerminalReadTracker", WHY)], &[]).len(),
            1
        );

        let closed = files("    active: Option<Read>,\n    queued: VecDeque<Read>,\n");
        assert_eq!(
            part_state_errors(&closed, &[], &still_open),
            [
                "PART_STATE_STILL_OPEN lists `TerminalReadTracker` in `lever/src/service`, and every field of it stays inside its part now: move it to PART_STATE, with why what it keeps is its own"
            ]
        );
        assert_eq!(
            part_state_errors(&closed, &[], &[(service, "HarnessSlots")]),
            [
                "PART_STATE_STILL_OPEN lists `HarnessSlots` in `lever/src/service`, but no file under `lever/src/service` declares a struct `HarnessSlots`"
            ]
        );
    }

    #[test]
    fn a_folder_part_in_another_crate_is_checked_from_its_parent_directory() {
        let agent = "apps/shell/src/agent";
        let files = |fields: &str| {
            sources(&[
                ("apps/shell/src/agent/mod.rs", "pub(crate) mod state;\n"),
                (
                    "apps/shell/src/agent/state/mod.rs",
                    &format!("mod events;\npub(crate) struct AgentState {{\n{fields}}}\n"),
                ),
                ("apps/shell/src/agent/state/events.rs", "impl super::AgentState {}\n"),
            ])
        };
        let open = files("    pub(crate) list_view: bool,\n    connected: bool,\n");
        assert_eq!(
            part_state_errors(&open, &[], &[(agent, "AgentState")]),
            Vec::<String>::new()
        );
        assert_eq!(
            part_state_errors(&open, &[(agent, "AgentState", WHY)], &[]),
            [
                "apps/shell/src/agent/state/mod.rs: `AgentState` keeps `list_view` as `pub(crate)`, which lets a module outside `apps/shell/src/agent/state` name it: what a part keeps is its own, so keep the field to the part and give the others a method"
            ]
        );
        let closed = files("    list_view: bool,\n    pub(in crate::agent::state) connected: bool,\n");
        assert_eq!(
            part_state_errors(&closed, &[(agent, "AgentState", WHY)], &[]),
            Vec::<String>::new()
        );
        assert_eq!(
            part_state_errors(&closed, &[], &[(agent, "AgentState")]),
            [
                "PART_STATE_STILL_OPEN lists `AgentState` in `apps/shell/src/agent`, and every field of it stays inside its part now: move it to PART_STATE, with why what it keeps is its own"
            ]
        );
    }
}
