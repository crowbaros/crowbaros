use super::edits::{Edit, Held, checked};
use super::lines::{ChangedLine, MAX_SHOWN, SHOWN_WIDTH, changed};
use super::records::MAX_RECORDS;
use super::words::MAX_ROWS;
use super::*;
use crate::root_helper::{MAX_FULCRUM_ACT_BYTES, MAX_FULCRUM_FRAME};
use crowbar_ipc::root_helper::{
    ActRow, ActWords, AppliedChanges, BatchWords, FulcrumAskRequest, MAX_APPLIED_FILES, MAX_APPLIED_PATH,
    MAX_BATCH_ACTS, SystemCopyFile, applied_path, applied_text, misleads,
};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

type Everything = BTreeMap<PathBuf, (u32, Vec<u8>)>;

struct Machine {
    dir: TempDir,
    files: Files,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("root/etc/conf.d")).unwrap();
        let machine = Self {
            files: Files::under(dir.path()),
            dir,
        };
        for folder in ["", "etc", "etc/conf.d"] {
            machine.set_mode(folder, 0o755);
        }
        machine
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join("root").join(path.trim_start_matches('/'))
    }

    fn put(&self, path: &str, text: &str, mode: u32) {
        let _ = fs::remove_file(self.at(path));
        fs::write(self.at(path), text).unwrap();
        self.set_mode(path, mode);
    }

    fn set_mode(&self, path: &str, mode: u32) {
        fs::set_permissions(self.at(path), Permissions::from_mode(mode)).unwrap();
    }

    fn text(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.at(path)).ok()
    }

    fn everything(&self) -> Everything {
        fn visit(folder: &Path, found: &mut Everything) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                let bytes = if meta.is_file() {
                    fs::read(&path).unwrap_or_default()
                } else {
                    Vec::new()
                };
                if meta.is_dir() {
                    visit(&path, found);
                }
                found.insert(path, (meta.permissions().mode(), bytes));
            }
        }
        let mut found = Everything::new();
        visit(&self.dir.path().join("root"), &mut found);
        found
    }

    fn apply(&self, changes: &[SystemCopyEdit]) -> Result<FilesAct, Refusal> {
        self.files
            .apply(&serde_json::json!({ "changes": changes }), &CallerIdentity::Person)
    }

    fn undo(&self, record: &str) -> Result<FilesAct, Refusal> {
        self.files
            .undo(&serde_json::json!({ "record": record }), &CallerIdentity::Person)
    }

    fn change(&self, changes: &[SystemCopyEdit]) -> AppliedChanges {
        self.files.run(&self.apply(changes).unwrap()).unwrap()
    }

    fn state_of(&self, record: &str) -> (AppliedState, Vec<AppliedFileState>) {
        let records = self.files.applied().unwrap().records;
        let found = records.into_iter().find(|kept| kept.record == record).unwrap();
        (found.state, found.files.iter().map(|file| file.state).collect())
    }
}

fn wait_for_a_later_millisecond() {
    std::thread::sleep(std::time::Duration::from_millis(2));
}

fn file(text: &str) -> Option<SystemCopyFile> {
    with_mode("0644", text)
}

fn with_mode(mode: &str, text: &str) -> Option<SystemCopyFile> {
    Some(SystemCopyFile {
        mode: mode.into(),
        text: text.into(),
    })
}

fn to(path: &str, before: Option<SystemCopyFile>, after: Option<SystemCopyFile>) -> SystemCopyEdit {
    SystemCopyEdit {
        path: path.into(),
        before,
        after,
    }
}

fn read_back(shown: &str) -> String {
    if let Some(escaped) = shown.strip_prefix("$'").and_then(|rest| rest.strip_suffix('\'')) {
        let mut out = String::new();
        let mut chars = escaped.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next().unwrap() {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let digits: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                    out.push(char::from_u32(u32::from_str_radix(&digits, 16).unwrap()).unwrap());
                }
                quoted => out.push(quoted),
            }
        }
        return out;
    }
    match shown.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')) {
        Some(quoted) => quoted.replace("'\\''", "'"),
        None => shown.to_owned(),
    }
}

fn sections(act: &FilesAct) -> BatchWords {
    match act.words() {
        AskAct::Batch(batch) => batch,
        AskAct::One(act) => panic!("one act: {act:?}"),
    }
}

fn of_file<'a>(acts: &'a [ActWords], path: &'a str) -> impl Iterator<Item = &'a ActWords> {
    acts.iter()
        .filter(move |act| act.rows[0].label == "File" && read_back(&act.rows[0].value) == path)
}

/// What a reader who has only the ask and the file as it was makes of it.
fn as_shown(before: &str, path: &str, acts: &[ActWords]) -> String {
    let (mut removed, mut added) = (BTreeMap::new(), BTreeMap::new());
    for row in of_file(acts, path).flat_map(|act| &act.rows[1..]) {
        let (label, end) = match row.label.strip_suffix(", no line break") {
            Some(label) => (label, ""),
            None => (row.label.as_str(), "\n"),
        };
        let Some((act, number)) = label.split_once(" line ") else {
            continue;
        };
        let lines = match act {
            "Adds" => &mut added,
            "Removes" => &mut removed,
            other => panic!("{other}"),
        };
        let line = read_back(&row.value) + end;
        assert!(lines.insert(number.parse::<usize>().unwrap(), line).is_none());
    }
    let mut kept = Vec::new();
    for (index, line) in before.split_inclusive('\n').enumerate() {
        match removed.remove(&(index + 1)) {
            Some(shown) => assert_eq!(shown, line),
            None => kept.push(line.to_owned()),
        }
    }
    assert!(
        removed.is_empty(),
        "a line that was not there is taken out: {removed:?}"
    );
    let mut kept = kept.into_iter();
    let mut text = String::new();
    for number in 1.. {
        match added.remove(&number).or_else(|| kept.next()) {
            Some(line) => text.push_str(&line),
            None => break,
        }
    }
    assert!(added.is_empty(), "a line is put in past the end: {added:?}");
    text
}

fn any_line() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => "[ab]{0,2}",
        2 => "[ab \\t'$\\\\]{0,6}",
        1 => "\\$?'[ab\\\\u{}20E ]{0,9}'",
        1 => prop::collection::vec(any::<char>().prop_filter("a file may hold it", |c| !misleads(*c)), 0..6)
            .prop_map(|chars| chars.into_iter().collect()),
        1 => prop::sample::select(vec!["\\u{202E}", " a ", "''", "# \u{5d0} yes", "\u{627}", "\u{10900}\t"]).prop_map(str::to_owned),
    ]
}

fn any_text() -> impl Strategy<Value = String> {
    (prop::collection::vec(any_line(), 0..12), any::<bool>())
        .prop_map(|(lines, ended)| {
            let mut text = lines.join("\n");
            if ended && !text.is_empty() {
                text.push('\n');
            }
            text
        })
        .prop_filter("a file may hold it", |text| applied_text(text).is_ok())
}

fn any_side() -> impl Strategy<Value = Option<SystemCopyFile>> {
    let mode = prop::sample::select(vec!["0644", "0644", "0755", "0444"]);
    prop::option::weighted(
        0.8,
        (mode, any_text()).prop_map(|(mode, text)| SystemCopyFile {
            mode: mode.into(),
            text,
        }),
    )
}

const PATHS: [&str; 5] = [
    "/etc/one",
    "/etc/two",
    "/etc/conf.d/three",
    "/etc/conf.d/it's 4",
    "/etc/five",
];

fn any_changes() -> impl Strategy<Value = Vec<SystemCopyEdit>> {
    prop::collection::btree_map(
        prop::sample::select(PATHS.to_vec()),
        (any_side(), any_side()),
        1..=PATHS.len(),
    )
    .prop_map(|changes| {
        changes
            .into_iter()
            .filter(|(_, (before, after))| before != after)
            .map(|(path, (before, after))| to(path, before, after))
            .collect::<Vec<_>>()
    })
    .prop_filter("something changes", |changes| !changes.is_empty())
}

fn act(edits: Vec<Edit>, undoes: Option<&str>, left: Vec<String>) -> FilesAct {
    FilesAct {
        delegated_copy: None,
        pending_record: None,
        edits,
        undoes: undoes.map(str::to_owned),
        left,
        asked_by: CallerIdentity::Person,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]
    #[test]
    fn what_the_ask_shows_turns_each_file_into_what_is_written(changes in any_changes()) {
        let act = act(checked(changes.clone()).unwrap(), None, Vec::new());
        let batch = sections(&act);
        for change in &changes {
            let text = |side: &Option<SystemCopyFile>| side.as_ref().map_or(String::new(), |file| file.text.clone());
            prop_assert_eq!(as_shown(&text(&change.before), &change.path, &batch.acts), text(&change.after));
            let first = of_file(&batch.acts, &change.path).next().unwrap();
            let (title, listed) = match (&change.before, &change.after) {
                (None, _) => ("Add a file", "Adds"),
                (_, None) => ("Remove a file", "Removes"),
                _ => ("Change a file", "Changes"),
            };
            prop_assert_eq!(&first.title, title);
            let rows = batch.acts[0].rows.iter().filter(|row| read_back(&row.value) == change.path);
            prop_assert_eq!(rows.map(|row| row.label.as_str()).collect::<Vec<_>>(), [listed]);
            let permissions = first.rows.iter().find(|row| row.label == "Permissions").map(|row| row.value.clone());
            prop_assert_eq!(permissions, match (&change.before, &change.after) {
                (None, Some(after)) => Some(after.mode.clone()),
                (Some(before), Some(after)) if before.mode != after.mode => {
                    Some(format!("{} becomes {}", before.mode, after.mode))
                }
                _ => None,
            });
        }
        prop_assert_eq!(batch.acts[0].rows.len(), changes.len());
    }

    #[test]
    fn the_order_a_caller_names_the_files_in_changes_nothing_of_the_ask(
        (changes, given) in any_changes().prop_flat_map(|changes| (Just(changes.clone()), Just(changes).prop_shuffle())),
    ) {
        let machine = starting_as(&changes);
        let act = machine.apply(&given).unwrap();
        prop_assert_eq!(&act, &machine.apply(&changes).unwrap());
        let listed: Vec<_> = sections(&act).acts[0].rows.iter().map(|row| read_back(&row.value)).collect();
        prop_assert!(listed.is_sorted());
    }

    #[test]
    fn the_lines_shown_are_the_fewest_and_the_same_for_the_way_back(before in any_text(), after in any_text()) {
        let lines = changed(&before, &after, usize::MAX).unwrap();
        let mut back = changed(&after, &before, usize::MAX).unwrap();
        for line in &mut back {
            line.added = !line.added;
        }
        let order = |lines: &mut Vec<ChangedLine<'_>>| {
            lines.sort_by_key(|line| (line.added, line.number));
        };
        let mut sorted = lines.clone();
        order(&mut sorted);
        order(&mut back);
        prop_assert_eq!(&sorted, &back);

        let (a, b): (Vec<_>, Vec<_>) = (before.split_inclusive('\n').collect(), after.split_inclusive('\n').collect());
        let mut common = vec![vec![0_usize; b.len() + 1]; a.len() + 1];
        for (i, x) in a.iter().enumerate() {
            for (j, y) in b.iter().enumerate() {
                common[i + 1][j + 1] = if x == y { common[i][j] + 1 } else { common[i][j + 1].max(common[i + 1][j]) };
            }
        }
        let fewest = a.len() + b.len() - 2 * common[a.len()][b.len()];
        prop_assert_eq!(lines.len(), fewest);
        prop_assert!(changed(&before, &after, fewest).is_some());
        prop_assert!(fewest == 0 || changed(&before, &after, fewest - 1).is_none());
    }

    #[test]
    fn a_line_is_shown_as_no_other_is(line in any_line()) {
        let shown = ChangedLine { added: true, number: 1, text: &line, ended: true }.shown();
        prop_assert_eq!(read_back(&shown), line);
        prop_assert!(!shown.is_empty() && !shown.ends_with(' ') && !shown.starts_with(' '));
        prop_assert!(!shown.contains(crate::root_helper::quote::misorders));
    }
}

fn contract_ask() -> Value {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../compositor/tests/fixtures/root-helper-ask/ask.files.request.json"
    )))
    .unwrap()
}

/// As many sections as an ask can have: one for all the files, and one for
/// each. A file needs a second once 15 of its lines change, and 120 lines give
/// 8 of the 16 files that many.
fn the_longest_ask() -> FilesAct {
    let changes = (1..=MAX_APPLIED_FILES)
        .map(|number| {
            let lines = if number <= MAX_SHOWN / MAX_ROWS.saturating_sub(1) {
                15
            } else {
                0
            };
            let after: String = (1..=lines).map(|line| format!("option_{line} = yes\n")).collect();
            to(
                &format!("/etc/example.d/{number:02}.conf"),
                file("# Example\n"),
                with_mode("0755", &format!("# Example\n{after}")),
            )
        })
        .collect();
    act(checked(changes).unwrap(), None, Vec::new())
}

#[test]
fn the_longest_ask_is_the_one_fulcrums_contract_holds() {
    let ask = FulcrumAskRequest::ask_for("rh-4242-4".into(), &CallerIdentity::Person, the_longest_ask().words());
    assert_eq!(serde_json::to_value(ask).unwrap(), contract_ask());
}

#[test]
fn the_most_text_an_ask_can_hold_fits_fulcrum() {
    let mut allowed = 0;
    for letter in ["\u{1f600}", "\u{4e00}", "\"", "\u{1e900}"] {
        let width = |text: &str| crate::root_helper::quote::quote_in_order(text).chars().count();
        let mut line = letter.repeat(SHOWN_WIDTH);
        while width(&line) > SHOWN_WIDTH {
            line.truncate(line.len() - letter.len());
        }
        let line = format!("{line}\n");
        for whole in 1..=MAX_SHOWN / (MAX_ROWS - 1) {
            let changes: Vec<_> = (0..MAX_APPLIED_FILES)
                .map(|number| {
                    let lines = if number < whole { MAX_SHOWN / whole } else { 0 };
                    to(&long_path(number), file(&line.repeat(lines)), with_mode("0755", ""))
                })
                .collect();
            let Ok(edits) = checked(changes) else { continue };
            let words = act(edits, None, Vec::new()).words();
            allowed += 1;
            assert!(
                words.words_bytes() <= MAX_FULCRUM_ACT_BYTES,
                "{letter} {whole}: {}",
                words.words_bytes()
            );
        }
    }
    assert!(allowed >= 28, "{allowed}");
}

fn long_changes() -> impl Strategy<Value = (Vec<SystemCopyEdit>, usize)> {
    let line = prop_oneof![
        8 => Just("a = 1\n".to_owned()),
        1 => (0_usize..700).prop_map(|long| format!("{}\n", "\u{5d0}".repeat(long / 4))),
        1 => (0_usize..200).prop_map(|long| format!("{}\n", "\u{1f600}".repeat(long))),
        1 => (0_usize..700).prop_map(|long| format!("{}\n", "\\\"".repeat(long / 2))),
    ];
    let files = prop::collection::vec(
        (prop::collection::vec(line, 0..34), any::<bool>()),
        1..=MAX_APPLIED_FILES,
    );
    (files, 0..MAX_APPLIED_FILES).prop_map(|(files, left)| {
        let changes: Vec<_> = files
            .into_iter()
            .enumerate()
            .map(|(number, (lines, gone))| {
                let sides = (file(&lines.concat()), with_mode("0755", "a\n"));
                let path = long_path(number);
                if gone {
                    to(&path, sides.0, None)
                } else {
                    to(&path, sides.0, sides.1)
                }
            })
            .collect();
        let left = left.min(MAX_APPLIED_FILES - changes.len());
        (changes, left)
    })
}

fn long_path(number: usize) -> String {
    let start = format!("/etc/{number:03}");
    let path = format!("{start}{}", "\u{5d0}".repeat((MAX_APPLIED_PATH - start.len()) / 2));
    assert!(applied_path(&path).is_ok() && path.len() == MAX_APPLIED_PATH);
    path
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn every_ask_that_is_allowed_fits_fulcrum_whole((changes, left) in long_changes()) {
        let paths: Vec<_> = (0..left).map(|number| long_path(100 + number)).collect();
        let checked = checked(changes.clone());
        let cost: usize = changes.iter().flat_map(|change| {
            let text = |side: &Option<SystemCopyFile>| side.as_ref().map_or(String::new(), |file| file.text.clone());
            let (before, after) = (text(&change.before), text(&change.after));
            changed(&before, &after, usize::MAX).unwrap().iter().map(ChangedLine::room).collect::<Vec<_>>()
        }).sum();
        let bytes: usize = changes.iter().flat_map(|change| [&change.before, &change.after]).flatten()
            .map(|file| file.text.len()).sum();
        prop_assert_eq!(
            checked.is_ok(),
            cost <= MAX_SHOWN && bytes <= crowbar_ipc::root_helper::MAX_APPLIED_BYTES,
            "{} {}", cost, bytes
        );
        let Ok(edits) = checked else { return Ok(()); };
        let act = act(edits, Some("a-00000000"), paths);
        let words = act.words();
        prop_assert!(words.words_bytes() <= MAX_FULCRUM_ACT_BYTES);
        let thread = CallerIdentity::Thread { thread_id: "t".repeat(255) };
        let frame = serde_json::to_vec(&FulcrumAskRequest::ask_for("r".repeat(64), &thread, words)).unwrap();
        prop_assert!(frame.len() <= MAX_FULCRUM_FRAME);
        let batch = sections(&act);
        let held = contract_ask()["act"]["acts"].as_array().unwrap().len();
        prop_assert!(batch.acts.len() <= held, "{} sections", batch.acts.len());
        prop_assert!(held <= MAX_BATCH_ACTS);
        for section in &batch.acts {
            prop_assert!((1..=MAX_ROWS).contains(&section.rows.len()));
            for ActRow { label, value, .. } in &section.rows {
                prop_assert!(!value.is_empty() && !label.is_empty() && label.len() <= 256);
            }
        }
    }
}

fn starting_as(changes: &[SystemCopyEdit]) -> Machine {
    let machine = Machine::new();
    for change in changes {
        if let Some(before) = &change.before {
            machine.put(
                &change.path,
                &before.text,
                u32::from_str_radix(&before.mode, 8).unwrap(),
            );
        }
    }
    machine
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]
    #[test]
    fn an_act_cut_short_anywhere_leaves_each_file_whole_and_its_record_says_which(
        changes in any_changes(), stop in 0_usize..=20, half_written in any::<bool>(),
    ) {
        let machine = starting_as(&changes);
        let started = machine.everything();
        let act = machine.apply(&changes).unwrap();
        let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
        let steps = act.edits.iter().enumerate().flat_map(|edit| STEPS.map(|step| (edit, step)));
        for ((index, edit), step) in steps.take(stop) {
            machine.files.step(step, index, edit, &mut kept).unwrap();
        }
        let records = machine.dir.path().join("state/records");
        if half_written {
            fs::write(records.join(format!("{}.new", kept.record)), "{\"version\"").unwrap();
        }
        let record = kept.record.clone();
        drop(kept);

        let again = Files::under(machine.dir.path());
        again.recover();

        prop_assert_eq!(fs::read_dir(&records).unwrap().count(), 1);
        let (state, files) = machine.state_of(&record);
        let mut applied = 0;
        for (edit, file) in act.edits.iter().zip(&files) {
            let (before, after) = (
                again.tree.holds(&edit.path, edit.before.as_ref()),
                again.tree.holds(&edit.path, edit.after.as_ref()),
            );
            prop_assert!(before != after, "{}", edit.path);
            prop_assert_eq!(*file, if after { AppliedFileState::Applied } else { AppliedFileState::NotApplied });
            applied += usize::from(after);
        }
        prop_assert!(applied >= stop.min(act.edits.len() * STEPS.len()) / STEPS.len());
        prop_assert_eq!(state, match applied {
            0 => AppliedState::NotApplied,
            all if all == files.len() => AppliedState::Applied,
            _ => AppliedState::Partial,
        });
        let named: Vec<_> = machine.everything().into_keys().collect();
        prop_assert!(!named.iter().any(|path| path.to_string_lossy().contains(".crowbar-")), "{:?}", named);

        match machine.undo(&record) {
            Ok(back) => {
                prop_assert_eq!(back.edits.len(), applied);
                again.run(&back).unwrap();
                prop_assert_eq!(machine.state_of(&record).0, AppliedState::Undone);
            }
            Err((code, _)) => prop_assert_eq!((code, applied), (RootErrorCode::Conflict, 0)),
        }
        prop_assert_eq!(machine.everything(), started);
    }

    #[test]
    fn one_file_that_is_not_as_expected_leaves_every_file_as_it_is(
        changes in any_changes(), which in any::<prop::sample::Index>(),
    ) {
        let machine = starting_as(&changes);
        let act = machine.apply(&changes).unwrap();
        let stale = which.get(&changes);
        match &stale.before {
            Some(before) => machine.put(&stale.path, &format!("{}!", before.text), 0o644),
            None => machine.put(&stale.path, "appeared", 0o644),
        }
        let before = machine.everything();
        let expected = (
            RootErrorCode::Conflict,
            format!(
                "Nothing changed. These are not what the change expects, or cannot be changed: {}. If the system changed since the copy was made, make a new copy.",
                quote_word(&stale.path)
            ),
        );
        prop_assert_eq!(machine.apply(&changes).unwrap_err(), expected.clone());
        prop_assert_eq!(machine.files.run(&act).unwrap_err(), expected);
        prop_assert_eq!(machine.everything(), before);
        prop_assert!(machine.files.applied().unwrap().records.is_empty());
    }
}

#[test]
fn a_change_is_applied_exactly_and_a_second_send_changes_nothing() {
    let machine = Machine::new();
    machine.put("/etc/motd", "welcome\n", 0o644);
    machine.put("/etc/old", "gone\n", 0o644);
    let changes = [
        to("/etc/motd", file("welcome\n"), with_mode("0755", "hello\n")),
        to("/etc/old", file("gone\n"), None),
        to("/etc/conf.d/new", None, file("")),
    ];
    let act = machine.apply(&changes).unwrap();
    let changed = machine.files.run(&act).unwrap();
    assert_eq!(changed.changed, ["/etc/conf.d/new", "/etc/motd", "/etc/old"]);
    assert_eq!(machine.text("/etc/motd").as_deref(), Some("hello\n"));
    assert_eq!(machine.everything()[&machine.at("/etc/motd")].0 & 0o7777, 0o755);
    assert_eq!(machine.text("/etc/old"), None);
    assert_eq!(machine.text("/etc/conf.d/new").as_deref(), Some(""));
    assert_eq!(
        machine.state_of(&changed.record),
        (AppliedState::Applied, vec![AppliedFileState::Applied; 3])
    );
    let after = machine.everything();
    assert_eq!(machine.apply(&changes).unwrap_err().0, RootErrorCode::Conflict);
    assert_eq!(machine.files.run(&act).unwrap_err().0, RootErrorCode::Conflict);
    assert_eq!(machine.everything(), after);
    assert_eq!(machine.files.applied().unwrap().records.len(), 1);
}

#[test]
fn an_undo_precedes_what_it_undid_even_in_the_same_millisecond() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    let ids = ["a-33333333", "a-22222222", "a-11111111"];
    for (i, id) in ids.iter().enumerate() {
        let mut act = if i == 0 {
            machine.apply(&[to("/etc/one", file("1\n"), file("one\n"))]).unwrap()
        } else {
            machine.undo(ids[i - 1]).unwrap()
        };
        act.pending_record = Some((*id).to_owned());
        let record = machine.files.run(&act).unwrap().record;
        let path = machine.dir.path().join(format!("state/records/{record}.json"));
        let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        saved["created_ms"] = 1_000.into();
        fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    }
    let files = Files::under(machine.dir.path());
    let listed = files.applied().unwrap().records;
    assert_eq!(
        listed.iter().map(|r| r.record.as_str()).collect::<Vec<_>>(),
        [ids[2], ids[1], ids[0]]
    );
}

#[test]
fn an_undo_takes_back_only_what_is_still_as_it_was_applied_and_can_itself_be_undone() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    machine.put("/etc/two", "2\n", 0o644);
    let changed = machine.change(&[
        to("/etc/one", file("1\n"), file("one\n")),
        to("/etc/two", file("2\n"), file("two\n")),
    ]);
    machine.put("/etc/two", "edited since\n", 0o644);
    let act = machine.undo(&changed.record).unwrap();
    let batch = sections(&act);
    assert_eq!(batch.title, "Undo changes to 1 file under /etc");
    assert_eq!(batch.acts.len(), 3);
    assert_eq!(batch.acts[0].rows, [ActRow::machine("Changes", "/etc/one")]);
    assert_eq!(batch.acts[1].title, "Leave these files");
    assert_eq!(batch.acts[1].rows, [ActRow::machine("File", "/etc/two")]);
    let undone = machine.files.run(&act).unwrap();
    assert_eq!(
        (undone.changed, undone.left),
        (vec!["/etc/one".into()], vec!["/etc/two".into()])
    );
    assert_eq!(machine.text("/etc/one").as_deref(), Some("1\n"));
    assert_eq!(machine.text("/etc/two").as_deref(), Some("edited since\n"));
    assert_eq!(
        machine.state_of(&changed.record),
        (
            AppliedState::Undone,
            vec![AppliedFileState::Undone, AppliedFileState::ChangedSince]
        )
    );
    let (code, message) = machine.undo(&changed.record).unwrap_err();
    assert_eq!(code, RootErrorCode::Conflict);
    assert!(message.contains("/etc/two"), "{message}");
    machine.files.run(&machine.undo(&undone.record).unwrap()).unwrap();
    assert_eq!(machine.text("/etc/one").as_deref(), Some("one\n"));
    machine.put("/etc/two", "2\n", 0o644);
    let (code, message) = machine.undo(&changed.record).unwrap_err();
    assert_eq!(code, RootErrorCode::Conflict);
    assert!(message.contains("have the change again: /etc/one."), "{message}");
    for record in ["", "a-0000000", "a-00000000", "../../etc/shadow"] {
        let (code, message) = machine.undo(record).unwrap_err();
        assert_eq!(code, RootErrorCode::InvalidInput, "{record}");
        assert!(message.contains("There is no record"), "{message}");
    }
}

#[test]
fn no_reason_a_file_cannot_be_changed_is_told_apart_from_another() {
    let machine = Machine::new();
    let outside = machine.dir.path().join("root/outside");
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, Permissions::from_mode(0o755)).unwrap();
    fs::write(outside.join("file"), "text\n").unwrap();
    for folder in ["closed", "open", "private", "barred"] {
        fs::create_dir(machine.at(&format!("/etc/{folder}"))).unwrap();
        machine.put(&format!("/etc/{folder}/file"), "text\n", 0o644);
    }
    machine.set_mode("/etc/closed", 0o700);
    machine.set_mode("/etc/open", 0o777);
    machine.set_mode("/etc/private", 0o750);
    machine.set_mode("/etc/barred", 0o705);
    machine.put("/etc/secret", "text\n", 0o600);
    machine.put("/etc/runs", "text\n", 0o4755);
    machine.put("/etc/named", "text\n", 0o644);
    fs::hard_link(machine.at("/etc/named"), machine.at("/etc/again")).unwrap();
    symlink(outside.join("file"), machine.at("/etc/link")).unwrap();
    symlink(&outside, machine.at("/etc/linked")).unwrap();
    fs::create_dir(machine.at("/etc/folder")).unwrap();
    let before = machine.everything();
    for path in [
        "/etc/closed/file",
        "/etc/open/file",
        "/etc/private/file",
        "/etc/barred/file",
        "/etc/secret",
        "/etc/runs",
        "/etc/named",
        "/etc/link",
        "/etc/linked/file",
        "/etc/folder",
        "/etc/missing",
        "/etc/no/such",
    ] {
        let expected = (
            RootErrorCode::Conflict,
            format!(
                "Nothing changed. These are not what the change expects, or cannot be changed: {path}. If the system changed since the copy was made, make a new copy."
            ),
        );
        for mode in ["0644", "0755"] {
            for after in [None, file("other\n")] {
                assert_eq!(
                    machine
                        .apply(&[to(path, with_mode(mode, "text\n"), after)])
                        .unwrap_err(),
                    expected
                );
            }
        }
        if path != "/etc/missing" {
            assert_eq!(machine.apply(&[to(path, None, file("new\n"))]).unwrap_err(), expected);
        }
    }
    for path in [
        "/etc/closed/new",
        "/etc/private/new",
        "/etc/barred/new",
        "/etc/open/new",
        "/etc/linked/new",
    ] {
        assert_eq!(
            machine.apply(&[to(path, None, file("new\n"))]).unwrap_err().0,
            RootErrorCode::Conflict,
            "{path}"
        );
    }
    assert_eq!(machine.everything(), before);
}

#[test]
fn a_folder_or_a_file_swapped_for_a_link_after_the_yes_leads_nowhere() {
    for swapped in ["/etc/conf.d", "/etc/conf.d/file"] {
        for step in 0..2 {
            let machine = Machine::new();
            machine.put("/etc/conf.d/file", "text\n", 0o644);
            let outside = machine.dir.path().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::set_permissions(&outside, Permissions::from_mode(0o755)).unwrap();
            fs::write(outside.join("file"), "text\n").unwrap();
            let act = machine
                .apply(&[to("/etc/conf.d/file", file("text\n"), file("other\n"))])
                .unwrap();
            let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
            if step == 1 {
                machine.files.step(Step::Write, 0, &act.edits[0], &mut kept).unwrap();
            }
            fs::rename(machine.at(swapped), machine.at("/etc/moved")).unwrap();
            let target = if swapped.ends_with("file") {
                outside.join("file")
            } else {
                outside.clone()
            };
            symlink(target, machine.at(swapped)).unwrap();
            let ended = STEPS[step..]
                .iter()
                .try_for_each(|step| machine.files.step(*step, 0, &act.edits[0], &mut kept));
            assert!(ended.is_err(), "{swapped}");
            assert_eq!(fs::read_to_string(outside.join("file")).unwrap(), "text\n");
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        }
    }
}

#[test]
fn a_file_that_appears_or_changes_during_the_act_is_not_lost() {
    let machine = Machine::new();
    machine.put("/etc/old", "old\n", 0o644);
    let act = machine
        .apply(&[
            to("/etc/new", None, file("ours\n")),
            to("/etc/old", file("old\n"), None),
        ])
        .unwrap();
    let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
    machine.files.step(Step::Write, 0, &act.edits[0], &mut kept).unwrap();
    machine.put("/etc/new", "theirs\n", 0o644);
    machine.put("/etc/old", "theirs\n", 0o644);
    for (index, edit) in act.edits.iter().enumerate() {
        assert!(machine.files.step(Step::Place, index, edit, &mut kept).is_err());
    }
    machine.files.recover();
    assert_eq!(machine.text("/etc/new").as_deref(), Some("theirs\n"));
    assert_eq!(machine.text("/etc/old").as_deref(), Some("theirs\n"));
    assert_eq!(
        machine.state_of(&kept.record),
        (AppliedState::NotApplied, vec![AppliedFileState::ChangedSince; 2])
    );
}

#[test]
fn an_act_that_fails_partway_says_what_changed_and_how_to_take_it_back() {
    let machine = Machine::new();
    machine.put("/etc/a", "1\n", 0o644);
    machine.put("/etc/conf.d/two", "2\n", 0o644);
    let changes = [
        to("/etc/a", file("1\n"), file("one\n")),
        to("/etc/conf.d/two", file("2\n"), file("two\n")),
        to("/etc/three", None, file("3\n")),
    ];
    machine.set_mode("/etc/conf.d", 0o555);
    let (code, message) = machine.files.run(&machine.apply(&changes).unwrap()).unwrap_err();
    machine.set_mode("/etc/conf.d", 0o755);
    assert_eq!(code, RootErrorCode::IoError);
    let record = machine.files.applied().unwrap().records[0].record.clone();
    for part in [
        "Stopped at /etc/conf.d/two",
        "Changed: /etc/a.",
        "Not changed: /etc/conf.d/two, /etc/three.",
        &format!("crowbar system-copy undo {record}"),
    ] {
        assert!(message.contains(part), "{message}");
    }
    use AppliedFileState::{Applied, NotApplied};
    assert_eq!(
        machine.state_of(&record),
        (AppliedState::Partial, vec![Applied, NotApplied, NotApplied])
    );
    machine.files.run(&machine.undo(&record).unwrap()).unwrap();
    assert_eq!(machine.text("/etc/a").as_deref(), Some("1\n"));

    machine.set_mode("/etc/conf.d", 0o555);
    let (_, message) = machine.files.run(&machine.apply(&changes[1..]).unwrap()).unwrap_err();
    machine.set_mode("/etc/conf.d", 0o755);
    assert!(
        message.contains("Nothing changed.") && !message.contains("undo"),
        "{message}"
    );
}

#[test]
fn records_are_bounded_and_one_that_is_unfinished_is_never_dropped() {
    let machine = Machine::new();
    machine.put("/etc/one", "0\n", 0o644);
    machine.put("/etc/two", "0\n", 0o644);
    let act = machine
        .apply(&[
            to("/etc/one", file("0\n"), file("part\n")),
            to("/etc/two", file("0\n"), file("part\n")),
        ])
        .unwrap();
    let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
    for step in STEPS {
        machine.files.step(step, 0, &act.edits[0], &mut kept).unwrap();
    }
    machine.files.recover();
    assert_eq!(machine.state_of(&kept.record).0, AppliedState::Partial);
    let mut first = None;
    for number in 0..=MAX_RECORDS {
        wait_for_a_later_millisecond();
        let changed = machine.change(&[to(
            "/etc/two",
            file(&format!("{number}\n")),
            file(&format!("{}\n", number + 1)),
        )]);
        first.get_or_insert(changed.record);
    }
    let records = machine.files.applied().unwrap().records;
    assert_eq!(records.len(), MAX_RECORDS);
    assert!(records.iter().any(|record| record.record == kept.record));
    assert!(!records.iter().any(|record| Some(&record.record) == first.as_ref()));
    let folder = machine.dir.path().join("state/records");
    assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);

    let partial = fs::read_to_string(folder.join(format!("{}.json", kept.record))).unwrap();
    for record in records {
        let text = partial.replace(&kept.record, &record.record);
        fs::write(folder.join(format!("{}.json", record.record)), text).unwrap();
    }
    let one_more = [to("/etc/conf.d/new", None, file("new\n"))];
    let (code, message) = machine.files.run(&machine.apply(&one_more).unwrap()).unwrap_err();
    assert_eq!(code, RootErrorCode::Conflict);
    assert!(message.starts_with("Nothing changed."), "{message}");
    assert_eq!(machine.text("/etc/conf.d/new"), None);
    machine.put("/etc/one", "0\n", 0o644);
    machine.change(&one_more);
    assert_eq!(machine.files.applied().unwrap().records.len(), MAX_RECORDS);
}

#[test]
fn nothing_changes_when_the_record_cannot_be_kept_for_root_alone() {
    let machine = Machine::new();
    let records = machine.dir.path().join("state/records");
    fs::create_dir_all(&records).unwrap();
    fs::set_permissions(&records, Permissions::from_mode(0o755)).unwrap();
    let act = machine.apply(&[to("/etc/new", None, file("new\n"))]).unwrap();
    let (code, message) = machine.files.run(&act).unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert!(message.starts_with("Nothing changed."), "{message}");
    assert_eq!(machine.text("/etc/new"), None);
}

#[test]
fn what_an_act_may_not_name_or_hold_is_refused_before_the_system_is_looked_at() {
    let machine = Machine::new();
    let new = |path: &str| to(path, None, file("text\n"));
    let long = "a".repeat(SHOWN_WIDTH * MAX_SHOWN + 1);
    let many = "a\n".repeat(MAX_SHOWN + 1);
    let half = "a\n".repeat(MAX_SHOWN / 2 + 1);
    let big = "a".repeat(32 << 10);
    for changes in [
        vec![],
        (0..=MAX_APPLIED_FILES).map(|n| new(&format!("/etc/{n}"))).collect(),
        vec![new("/etc/a"), new("/etc/a")],
        vec![to("/etc/a", None, None)],
        vec![to("/etc/a", file("same"), file("same"))],
        vec![new("etc/a")],
        vec![new("/usr/bin/a")],
        vec![new("/etc/../usr/a")],
        vec![to("/etc/a", None, with_mode("644", ""))],
        vec![to("/etc/a", None, with_mode("0o64", ""))],
        vec![to("/etc/a", None, with_mode("4755", ""))],
        vec![to("/etc/a", with_mode("0666", "x"), file("y"))],
        vec![to("/etc/a", with_mode("0600", "x"), file("y"))],
        vec![to("/etc/a", None, file("a\r\n"))],
        vec![to("/etc/a", None, file("a\u{202e}b\n"))],
        vec![to("/etc/a", file("a\u{2800}b\n"), None)],
        vec![new("/etc/a\u{200b}")],
        vec![to("/etc/a", None, file(&format!("{big}a")))],
        vec![to("/etc/a", None, file(&many))],
        vec![to("/etc/a", None, file(&long))],
        vec![to("/etc/a", None, file(&half)), to("/etc/b", file(&half), None)],
        ["a", "b"]
            .map(|name| to(&format!("/etc/{name}"), file(&big), with_mode("0755", &big)))
            .into(),
    ] {
        let refused = machine.apply(&changes).unwrap_err();
        assert_eq!(refused.0, RootErrorCode::InvalidInput, "{refused:?}");
    }
    for protected in ["/etc/sudoers.d/me", "/etc/profile.d/me.sh", "/etc/sv/me/run"] {
        let refused = machine.apply(&[new(protected)]).unwrap_err();
        assert_eq!(refused.0, RootErrorCode::PermissionDenied);
    }
    for args in [
        serde_json::json!({}),
        serde_json::json!({"changes": "all"}),
        serde_json::json!({"changes": [], "sudo": true}),
        serde_json::json!({"changes": [{"path": "/etc/a", "owner": "me"}]}),
        serde_json::json!([]),
    ] {
        let refused = machine.files.apply(&args, &CallerIdentity::Person).unwrap_err();
        assert_eq!(refused.0, RootErrorCode::InvalidInput, "{args}");
    }
}

#[test]
fn a_file_with_attributes_is_not_changed() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    let held = Held {
        mode: 0o644,
        text: "1\n".into(),
    };
    assert!(machine.files.tree.holds("/etc/one", Some(&held)));
    let marked = std::process::Command::new("setfattr")
        .args(["-n", "user.note", "-v", "kept"])
        .arg(machine.at("/etc/one"))
        .status();
    if marked.is_ok_and(|status| status.success()) {
        assert!(!machine.files.tree.holds("/etc/one", Some(&held)));
    }
}

#[test]
fn a_folder_with_an_access_list_is_not_passed_through() {
    let machine = Machine::new();
    machine.put("/etc/conf.d/one", "1\n", 0o644);
    let held = Held {
        mode: 0o644,
        text: "1\n".into(),
    };
    assert!(machine.files.tree.holds("/etc/conf.d/one", Some(&held)));
    for (folder, kind) in [("/etc", "u:65534:---"), ("/etc/conf.d", "d:u:65534:rwx")] {
        let set = |args: [&str; 2]| {
            std::process::Command::new("setfacl")
                .args(args)
                .arg(machine.at(folder))
                .status()
        };
        if set(["-m", kind]).is_ok_and(|status| status.success()) {
            machine.set_mode(folder, 0o755);
            assert!(!machine.files.tree.holds("/etc/conf.d/one", Some(&held)), "{kind}");
            assert!(!machine.files.tree.holds("/etc/conf.d/new", None), "{kind}");
            assert!(set(["-b", "--"]).unwrap().success());
        }
    }
    assert!(machine.files.tree.holds("/etc/conf.d/one", Some(&held)));
}

#[test]
fn a_record_that_could_not_be_marked_undone_is_still_told_as_undone() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    let applied = machine.change(&[to("/etc/one", file("1\n"), file("one\n"))]).record;
    let named = machine.dir.path().join(format!("state/records/{applied}.json"));
    let unmarked = fs::read(&named).unwrap();
    machine.files.run(&machine.undo(&applied).unwrap()).unwrap();
    fs::write(&named, unmarked).unwrap();
    assert_eq!(
        machine.state_of(&applied),
        (AppliedState::Undone, vec![AppliedFileState::Undone])
    );
}

#[test]
fn an_undo_names_a_file_that_has_the_change_again() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    machine.put("/etc/two", "2\n", 0o644);
    let both = [
        to("/etc/one", file("1\n"), file("one\n")),
        to("/etc/two", file("2\n"), file("two\n")),
    ];
    let first = machine.change(&both).record;
    machine.put("/etc/two", "edited since\n", 0o644);
    machine.files.run(&machine.undo(&first).unwrap()).unwrap();
    machine.change(&both[..1]);
    let (_, message) = machine.undo(&first).unwrap_err();
    assert!(message.contains("changed these since: /etc/two."), "{message}");
    assert!(message.contains("have the change again: /etc/one."), "{message}");
    machine.put("/etc/two", "two\n", 0o644);
    let undone = machine.files.run(&machine.undo(&first).unwrap()).unwrap();
    assert_eq!(
        (undone.changed, undone.left),
        (vec!["/etc/two".into()], vec!["/etc/one".into()])
    );
}

#[test]
fn a_record_of_a_file_that_is_protected_since_is_still_settled() {
    let machine = Machine::new();
    let act = machine.apply(&[to("/etc/new", None, file("new\n"))]).unwrap();
    let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
    for step in [Step::Write, Step::Place] {
        machine.files.step(step, 0, &act.edits[0], &mut kept).unwrap();
    }
    fs::rename(machine.at("/etc/new"), machine.at("/etc/passwd")).unwrap();
    let named = machine.dir.path().join(format!("state/records/{}.json", kept.record));
    let text = fs::read_to_string(&named).unwrap();
    fs::write(&named, text.replace("/etc/new", "/etc/passwd")).unwrap();
    machine.files.recover();
    assert_eq!(machine.state_of(&kept.record).0, AppliedState::Applied);
    assert_eq!(
        machine.undo(&kept.record).unwrap_err().0,
        RootErrorCode::PermissionDenied
    );
}

#[test]
fn a_file_that_is_protected_since_does_not_stop_an_undo_that_leaves_it_alone() {
    let machine = Machine::new();
    let both = ["/etc/new", "/etc/other"].map(|path| to(path, None, file("new\n")));
    let applied = machine.change(&both).record;
    let named = machine.dir.path().join(format!("state/records/{applied}.json"));
    let text = fs::read_to_string(&named).unwrap();
    fs::write(&named, text.replace("/etc/new", "/etc/passwd")).unwrap();
    machine.put("/etc/passwd", "changed since\n", 0o644);
    let undone = machine.files.run(&machine.undo(&applied).unwrap()).unwrap();
    assert_eq!(
        (undone.changed, undone.left),
        (vec!["/etc/other".into()], vec!["/etc/passwd".into()])
    );
}

#[test]
fn an_undo_keeps_the_record_it_takes_back_when_the_store_is_full() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    machine.put("/etc/two", "0\n", 0o644);
    let oldest = machine.change(&[to("/etc/one", file("1\n"), file("one\n"))]).record;
    for number in 1..MAX_RECORDS {
        machine.change(&[to(
            "/etc/two",
            file(&format!("{}\n", number - 1)),
            file(&format!("{number}\n")),
        )]);
    }
    let back = machine.undo(&oldest).unwrap();
    machine.files.run(&back).unwrap();
    assert_eq!(
        machine.state_of(&oldest),
        (AppliedState::Undone, vec![AppliedFileState::Undone])
    );
    assert_eq!(machine.files.applied().unwrap().records.len(), MAX_RECORDS);
}

#[test]
fn an_undo_has_room_when_every_record_was_cut_short() {
    let machine = Machine::new();
    let paths: Vec<_> = (0..MAX_RECORDS).map(|number| format!("/etc/{number}")).collect();
    let mut records = Vec::new();
    for path in &paths {
        let other = format!("{path}-other");
        let act = machine
            .apply(&[to(path, None, file("new\n")), to(&other, None, file("new\n"))])
            .unwrap();
        let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
        for step in STEPS {
            machine.files.step(step, 0, &act.edits[0], &mut kept).unwrap();
        }
        machine.files.recover();
        records.push(kept.record);
    }
    let new = [to("/etc/new", None, file("new\n"))];
    assert_eq!(
        machine.files.run(&machine.apply(&new).unwrap()).unwrap_err().0,
        RootErrorCode::Conflict
    );
    machine.files.run(&machine.undo(&records[0]).unwrap()).unwrap();
    assert_eq!(machine.text(&paths[0]), None);
    assert_eq!(machine.state_of(&records[0]).0, AppliedState::Undone);
    machine.change(&new);
    assert_eq!(machine.files.applied().unwrap().records.len(), MAX_RECORDS);
}

#[test]
fn a_record_is_told_as_it_was_saved_while_an_undo_of_it_runs() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    machine.put("/etc/two", "2\n", 0o644);
    let applied = machine
        .change(&[
            to("/etc/one", file("1\n"), file("one\n")),
            to("/etc/two", file("2\n"), file("two\n")),
        ])
        .record;
    let back = machine.undo(&applied).unwrap();
    let running = Running::begin(&machine.files.running);
    let mut kept = machine.files.records.begin(&back, &machine.files.tree).unwrap();
    for step in STEPS {
        machine.files.step(step, 0, &back.edits[0], &mut kept).unwrap();
    }
    assert_eq!(machine.state_of(&applied).0, AppliedState::Applied);
    drop(running);
    assert_eq!(machine.state_of(&applied).0, AppliedState::Partial);
}

#[test]
fn an_act_whose_end_could_not_be_recorded_can_be_undone_without_a_restart() {
    let machine = Machine::new();
    machine.put("/etc/one", "1\n", 0o644);
    machine.put("/etc/two", "2\n", 0o644);
    let act = machine
        .apply(&[
            to("/etc/one", file("1\n"), file("one\n")),
            to("/etc/two", file("2\n"), file("two\n")),
        ])
        .unwrap();
    let mut kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
    for step in [Step::Write, Step::Place] {
        machine.files.step(step, 0, &act.edits[0], &mut kept).unwrap();
    }
    machine.files.step(Step::Write, 1, &act.edits[1], &mut kept).unwrap();
    {
        let _running = Running::begin(&machine.files.running);
        assert_eq!(machine.state_of(&kept.record).0, AppliedState::Applying);
        let (code, message) = machine.undo(&kept.record).unwrap_err();
        assert_eq!(code, RootErrorCode::Conflict);
        assert!(message.contains("still being applied"), "{message}");
    }
    assert_eq!(
        machine.state_of(&kept.record),
        (
            AppliedState::Partial,
            vec![AppliedFileState::Applied, AppliedFileState::NotApplied]
        )
    );
    machine.files.run(&machine.undo(&kept.record).unwrap()).unwrap();
    assert_eq!(machine.text("/etc/one").as_deref(), Some("1\n"));
    assert_eq!(machine.state_of(&kept.record).0, AppliedState::Undone);
    assert!(
        !machine
            .everything()
            .into_keys()
            .any(|path| path.to_string_lossy().contains(".crowbar-"))
    );
}

#[test]
fn a_record_that_cannot_be_saved_leaves_nothing_behind() {
    let machine = Machine::new();
    let act = machine.apply(&[to("/etc/new", None, file("new\n"))]).unwrap();
    let kept = machine.files.records.begin(&act, &machine.files.tree).unwrap();
    let folder = machine.dir.path().join("state/records");
    let named = folder.join(format!("{}.json", kept.record));
    fs::remove_file(&named).unwrap();
    fs::create_dir(&named).unwrap();
    assert!(machine.files.records.save(&kept).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]
    #[test]
    fn an_undo_cut_short_anywhere_leaves_both_records_true(changes in any_changes(), stop in 0_usize..=20) {
        let machine = starting_as(&changes);
        let applied = machine.change(&changes).record;
        let back = machine.undo(&applied).unwrap();
        let mut kept = machine.files.records.begin(&back, &machine.files.tree).unwrap();
        let steps = back.edits.iter().enumerate().flat_map(|edit| STEPS.map(|step| (edit, step)));
        for ((index, edit), step) in steps.take(stop) {
            machine.files.step(step, index, edit, &mut kept).unwrap();
        }

        let again = Files::under(machine.dir.path());
        again.recover();

        for (edit, file) in back.edits.iter().zip(machine.state_of(&applied).1) {
            let undone = again.tree.holds(&edit.path, edit.after.as_ref());
            prop_assert_eq!(file, if undone { AppliedFileState::Undone } else { AppliedFileState::Applied });
        }
        if machine.state_of(&applied).0 != AppliedState::Undone {
            again.run(&machine.undo(&applied).unwrap()).unwrap();
        }
        for change in &changes {
            prop_assert_eq!(machine.text(&change.path), change.before.as_ref().map(|file| file.text.clone()));
        }
    }
}

#[test]
fn a_letter_the_card_would_draw_out_of_order_may_be_applied_and_is_written_out() {
    for letter in [
        '\u{5d0}',
        '\u{627}',
        '\u{661}',
        '\u{7ca}',
        '\u{fb1d}',
        '\u{fefc}',
        '\u{10900}',
        '\u{1e900}',
    ] {
        let line = format!("# key {letter}");
        let act = act(
            checked(vec![to(&format!("/etc/a{letter}"), None, file(&line))]).unwrap(),
            None,
            Vec::new(),
        );
        let written = format!("\\u{{{:04X}}}'", u32::from(letter));
        let acts = sections(&act).acts;
        for shown in [&acts[0].rows[0], &acts[1].rows[0], &acts[1].rows[2]] {
            assert!(shown.value.ends_with(&written), "{shown:?}");
        }
    }
}
