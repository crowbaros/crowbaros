// SPDX-License-Identifier: MIT

use super::*;
use crate::watch::SpellingWatcher;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::{Barrier, mpsc};
use std::time::{Duration, Instant};

fn word(text: &str) -> SpellingWordArgs {
    SpellingWordArgs { word: text.to_owned() }
}

#[test]
fn defaults_are_read_only_and_personal_words_survive_restart_and_disabling() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().join("settings"));
    assert!(get(&paths).unwrap().enabled);
    assert!(!paths.dir.exists());
    add(&paths, &word("D’Arcy")).unwrap();
    let file = paths.dir.join(FILE_NAME);
    let before = file.metadata().unwrap();
    assert_eq!(before.permissions().mode() & 0o777, 0o600);
    add(&paths, &word("D'ARCY")).unwrap();
    remove(&paths, &word("CrowbarOS")).unwrap();
    assert_eq!(before.ino(), file.metadata().unwrap().ino());
    set(&paths, &SpellingSetArgs { enabled: false }).unwrap();
    add(&paths, &word("Élan")).unwrap();
    let reopened = SpellingPaths::in_dir(paths.dir);
    let saved = snapshot(&reopened).unwrap();
    assert!(!saved.enabled);
    assert_eq!(saved.words, ["D’Arcy", "Élan"]);
    for _ in 0..2 {
        remove(&reopened, &word("d'arcy")).unwrap();
    }
    set(&reopened, &SpellingSetArgs { enabled: true }).unwrap();
    assert_eq!(snapshot(&reopened).unwrap().words, ["Élan"]);
    remove(&reopened, &word("ÉLAN")).unwrap();
    assert!(snapshot(&reopened).unwrap().words.is_empty());
}

#[test]
fn one_valid_word_is_required_before_creating_storage() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().join("settings"));
    for text in ["", "two words", "D’", "file.rs", "a\nb", "x_1", "🙂", &"a".repeat(129)] {
        for change in [add, remove] {
            let error = change(&paths, &word(text)).unwrap_err();
            assert_eq!(error.kind, ErrorKind::InvalidInput);
        }
    }
    assert!(!paths.dir.exists());
}

fn until_saved(change: impl Fn() -> Result<Spelling, ActionError>) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Err(error) = change() {
        assert_eq!(error.kind, ErrorKind::Conflict, "{error}");
        assert!(Instant::now() < deadline, "the change was never saved: {error}");
    }
}

#[test]
fn concurrent_writers_merge_their_changes_under_one_lock() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().to_owned());
    add(&paths, &word("Obsolete")).unwrap();
    let words = ["Bluebell", "Redleaf", "Goldfield", "Frostwind", "Sunseed", "Springhill"];
    let ready = Barrier::new(words.len() + 2);
    std::thread::scope(|scope| {
        for text in words {
            let (ready, paths) = (&ready, &paths);
            scope.spawn(move || {
                ready.wait();
                until_saved(|| add(paths, &word(text)));
            });
        }
        scope.spawn(|| {
            ready.wait();
            until_saved(|| remove(&paths, &word("obsolete")));
        });
        ready.wait();
        until_saved(|| set(&paths, &SpellingSetArgs { enabled: false }));
    });
    let saved = snapshot(&paths).unwrap();
    assert!(!saved.enabled);
    assert_eq!(saved.words.len(), words.len());
    assert!(words.iter().all(|word| saved.words.iter().any(|w| w == word)));
}

#[test]
fn corrupt_or_oversized_input_is_never_disclosed_or_overwritten() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().to_owned());
    let file = paths.dir.join(FILE_NAME);
    for bytes in [
        r#"{"schema_version":1,"enabled":true,"words":["Privateword","privateword"]}"#,
        r#"{"schema_version":1,"enabled":false,"words":["Privateword word"]}"#,
        r#"{"schema_version":1,"enabled":"Privateword","words":[]}"#,
        r#"{"schema_version":1,"enabled":true,"words":[],"Privateword":true}"#,
        r#"{"schema_version":2,"enabled":true,"words":[]}"#,
        "broken",
        &" ".repeat(65537),
    ] {
        fs::write(&file, bytes).unwrap();
        for result in [
            get(&paths),
            add(&paths, &word("More")),
            set(&paths, &SpellingSetArgs { enabled: false }),
        ] {
            let error = result.unwrap_err();
            assert_eq!(error.kind, ErrorKind::CorruptState);
            assert!(!error.message.contains("Privateword"));
        }
        assert_eq!(fs::read(&file).unwrap(), bytes.as_bytes());
    }
}

#[test]
fn failed_write_keeps_the_previous_file_and_a_retry_can_succeed() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().to_owned());
    add(&paths, &word("Goldfield")).unwrap();
    let file = paths.dir.join(FILE_NAME);
    let before = fs::read(&file).unwrap();
    let original = home.path().join("original");
    let result = update(&paths, |saved| {
        saved.words.clear();
        fs::rename(&file, &original).unwrap();
        fs::create_dir(&file).unwrap();
        true
    });
    assert_eq!(result.unwrap_err().kind, ErrorKind::IoError);
    assert_eq!(fs::read(&original).unwrap(), before);
    fs::remove_dir(&file).unwrap();
    fs::rename(original, &file).unwrap();
    remove(&paths, &word("Goldfield")).unwrap();
    assert!(snapshot(&paths).unwrap().words.is_empty());
}

#[test]
fn a_full_dictionary_cannot_prevent_disabling_or_removing_words() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().to_owned());
    let mut saved = Snapshot::default();
    for n in 0..499 {
        let a = char::from(b'a' + (n / 26) as u8);
        let b = char::from(b'a' + (n % 26) as u8);
        saved.words.push(format!("{a}{b}{}", "a".repeat(126)));
    }
    let file = paths.dir.join(FILE_NAME);
    let length = serde_json::to_vec(&saved).unwrap().len();
    saved.words.push("b".repeat(65535 - length - 3));
    let bytes = serde_json::to_vec(&saved).unwrap();
    assert_eq!(bytes.len(), 65535);
    fs::write(&file, &bytes).unwrap();
    assert!(add(&paths, &word("Full")).is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    set(&paths, &SpellingSetArgs { enabled: false }).unwrap();
    assert_eq!(file.metadata().unwrap().len(), STORE.max_bytes);
    remove(&paths, &word(&saved.words[0])).unwrap();
    add(&paths, &word("More")).unwrap();
    assert!(!get(&paths).unwrap().enabled);
}

#[test]
fn subscription_observes_first_save_unreadable_state_and_recovery() {
    let home = tempfile::tempdir().unwrap();
    let paths = SpellingPaths::in_dir(home.path().join("settings"));
    let (sender, receiver) = mpsc::channel();
    let _watch = SpellingWatcher::spawn_with(paths.clone(), move |value| sender.send(value).is_ok()).unwrap();
    let receive = || receiver.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(receive().unwrap().enabled);
    add(&paths, &word("Northwind")).unwrap();
    assert_eq!(receive().unwrap().words, ["Northwind"]);
    let file = paths.dir.join(FILE_NAME);
    let bytes = fs::read(&file).unwrap();
    crowbar_fs::write_private_atomic(&file, b"{").unwrap();
    assert!(receive().is_err());
    crowbar_fs::write_private_atomic(&file, &bytes).unwrap();
    assert_eq!(receive().unwrap().words, ["Northwind"]);
}
