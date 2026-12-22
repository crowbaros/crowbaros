use super::{count_lines, write_sessions_file};
use crate::common::*;
use rustix::fs::{CWD, Mode, OFlags, mkfifoat, open};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const EMPTY: &[u8] = br#"{"info":{},"messages":[]}"#;
const NONEMPTY: &[u8] = br#"{"info":{},"messages":[{}]}"#;
const ARCHIVED: &[u8] = br#"{"info":{"time":{"archived":4000}},"messages":[{}]}"#;
const CHILD: &[u8] = br#"{"info":{"parentID":"ses_new"},"messages":[{}]}"#;

fn opencode(dir: &Path, db: &Path) -> Stub {
    scripted_opencode(dir, db, None)
}

fn scripted_opencode(dir: &Path, db: &Path, touch_on_start: Option<&Path>) -> Stub {
    let script = write_script(
        dir,
        &json!({
            "list_sessions": true, "sessions_file": db, "touch_on_list": dir.join("listings"),
            "session_id": "ses_owned", "touch_on_start": touch_on_start,
            "turns": [{"steps":[{"kind":"text","text":"Working"}],"stall":true}]
        }),
    );
    Stub::opencode(&script)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .env("STUB_EXPORT_DIR", dir.to_str().unwrap())
        .lever_args(&["--discovery-debounce-ms", "40"])
}

fn opencode_writing_on_list(dir: &Path, data: &Path, db: &Path, touch: &Path) -> Stub {
    let script = write_script(
        dir,
        &json!({"list_sessions": true, "sessions_file": data, "touch_on_list": touch}),
    );
    Stub::opencode(&script)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .env("STUB_EXPORT_DIR", dir.to_str().unwrap())
        .lever_args(&["--discovery-debounce-ms", "40"])
}

fn unstamped(name: &str) -> Value {
    json!({"session_id": format!("ses_{name}"), "cwd": "/tmp", "title": name})
}

fn session(name: &str, minute: usize) -> Value {
    let mut row = unstamped(name);
    row["updated_at"] = json!(format!("2026-04-10T10:{minute:02}:00Z"));
    row
}

fn hold_export(dir: &Path, name: &str) -> PathBuf {
    let fifo = dir.join(format!("export-ses_{name}.json"));
    mkfifoat(CWD, &fifo, Mode::RUSR | Mode::WUSR).unwrap();
    fifo
}

fn wait_for_reader(fifo: &Path) -> File {
    let mut writer = None;
    wait_until("OpenCode to open the scripted response", || {
        writer = open(fifo, OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).ok();
        writer.is_some()
    });
    writer.unwrap().into()
}

fn wait_for_attempt(fifo: &Path, attempt: usize) -> File {
    let exports = fifo.with_file_name("exports.log");
    wait_until(&format!("export attempt {attempt}"), || {
        count_lines(&exports) >= attempt
    });
    wait_for_reader(fifo)
}

fn watch_empty(lever: &RunningLever) -> UnixStream {
    let mut watcher = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list","watch":true}))["threads"],
        json!([])
    );
    watcher
}

fn watch_stalled_session(dir: &Path, db: &Path) -> (RunningLever, UnixStream, File) {
    watch_stalled_with(dir, db, opencode(dir, db))
}

fn watch_stalled_with(dir: &Path, data: &Path, stub: Stub) -> (RunningLever, UnixStream, File) {
    let held = hold_export(dir, "old");
    fs::write(dir.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(data, &json!([session("old", 1)]));
    let lever = stub.start(dir, my_uid());
    let watcher = watch_empty(&lever);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    (lever, watcher, wait_for_reader(&held))
}

fn expect_arrival(watcher: &mut UnixStream, name: &str, ignore: Option<&str>) -> String {
    loop {
        let update = read_frame(watcher).unwrap_or_else(|err| panic!("waiting for {name} on the list watch: {err}"));
        assert_eq!(update["event"], "thread-changes", "{update}");
        let mut changed = update["threads"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["thread"].as_str() != ignore);
        if let Some(row) = changed.next() {
            assert_eq!(row["title"], name, "{update}");
            assert!(changed.next().is_none(), "{update}");
            return row["thread"].as_str().unwrap().to_string();
        }
    }
}

#[test]
fn the_list_watch_shows_a_new_opencode_session_while_an_older_export_is_stalled() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let written = Instant::now();
    write_sessions_file(&db, &json!([session("old", 1), session("new", 2)]));
    expect_arrival(&mut watcher, "new", None);
    let elapsed = written.elapsed();
    assert!(elapsed < Duration::from_secs(3), "the new session took {elapsed:?}");

    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    write_frame(&mut watcher, &json!({"op":"list"})).unwrap();
    let listed = read_frame(&mut watcher).unwrap();
    assert_eq!(listed["reply"], "list", "{listed}");
    assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_new\n"
    );
}

#[test]
fn a_delayed_export_keeps_the_write_retry_delay_until_it_can_be_saved() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, mut reply) = watch_stalled_session(&dir.0, &db);
    let store = rusqlite::Connection::open(dir.0.join("state/lever.sqlite")).unwrap();
    store
        .execute_batch("CREATE TRIGGER refused BEFORE INSERT ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END;")
        .unwrap();
    for (attempt, delay) in [(2, 1), (3, 2)] {
        std::thread::sleep(Duration::from_millis(600));
        let released = Instant::now();
        reply.write_all(NONEMPTY).unwrap();
        drop(reply);
        reply = wait_for_attempt(&dir.0.join("export-ses_old.json"), attempt);
        let elapsed = released.elapsed();
        assert!(
            elapsed >= Duration::from_secs(delay),
            "attempt {attempt} after {elapsed:?}"
        );
    }
    store.execute_batch("DROP TRIGGER refused").unwrap();
    reply.write_all(NONEMPTY).unwrap();
    drop(reply);
    expect_arrival(&mut watcher, "old", None);
}

#[test]
fn a_foreground_export_cannot_publish_a_session_archived_while_it_ran() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "edited");
    let (lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    write_sessions_file(&db, &json!([session("old", 1), session("edited", 2)]));
    let mut stale = wait_for_reader(&held);
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(
        &db,
        &json!([session("old", 1), session("edited", 3), session("new", 4)]),
    );
    stale.write_all(NONEMPTY).unwrap();
    drop(stale);
    expect_arrival(&mut watcher, "new", None);
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
}

#[test]
fn a_new_session_is_listed_before_an_unstamped_session_is_checked_again() {
    for (response, new, delay_ms, writes_wal) in [
        (NONEMPTY, session("new", 2), 0, false),
        (EMPTY, session("new", 2), 0, false),
        (NONEMPTY, unstamped("new"), 0, false),
        (NONEMPTY, unstamped("new"), 0, true),
        (EMPTY, unstamped("new"), 700, false),
    ] {
        let dir = TempDir::new();
        let db = dir.0.join("opencode.db");
        let held = hold_export(&dir.0, "edited");
        let stub = if writes_wal {
            let wal = dir.0.join("opencode.db-wal");
            opencode_writing_on_list(&dir.0, &db, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap())
        } else {
            opencode(&dir.0, &db)
        };
        let (lever, mut watcher, mut older) = watch_stalled_with(&dir.0, &db, stub);
        write_sessions_file(&db, &json!([session("old", 1), unstamped("edited")]));
        let mut first = wait_for_reader(&held);
        replace_with_fifo(&held);
        write_sessions_file(&db, &json!([session("old", 1), unstamped("edited"), new]));
        std::thread::sleep(Duration::from_millis(delay_ms));
        first.write_all(response).unwrap();
        drop(first);

        let mut recheck = wait_for_reader(&held);
        let mut client = handshake(&lever.person);
        let listed = ask_lever(&mut client, json!({"op":"list"}));
        assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
        assert_eq!(listed["threads"][0]["title"], "new");
        expect_arrival(&mut watcher, "new", None);

        fs::remove_file(&held).unwrap();
        fs::write(&held, ARCHIVED).unwrap();
        recheck.write_all(ARCHIVED).unwrap();
        drop(recheck);
        older.write_all(NONEMPTY).unwrap();
        drop(older);
        expect_arrival(&mut watcher, "old", None);
        write_frame(&mut watcher, &json!({"op":"list"})).unwrap();
        let listed = read_frame(&mut watcher).unwrap();
        assert_eq!(listed["reply"], "list", "{listed}");
        assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    }
}

#[test]
fn a_write_during_a_later_export_invalidates_earlier_results_in_the_batch() {
    for stamped in [true, false] {
        let dir = TempDir::new();
        let db = dir.0.join("opencode.db");
        let first = dir.0.join("export-ses_first.json");
        fs::write(&first, NONEMPTY).unwrap();
        let last = hold_export(&dir.0, "last");
        let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
        let first_row = |n| {
            if stamped {
                session("first", n)
            } else {
                unstamped("first")
            }
        };
        write_sessions_file(&db, &json!([session("old", 1), first_row(3), unstamped("last")]));
        let mut output = wait_for_reader(&last);
        fs::write(&first, ARCHIVED).unwrap();
        fs::remove_file(&last).unwrap();
        fs::write(&last, EMPTY).unwrap();
        write_sessions_file(
            &db,
            &json!([session("old", 1), first_row(4), unstamped("last"), session("new", 5)]),
        );
        output.write_all(EMPTY).unwrap();
        drop(output);
        expect_arrival(&mut watcher, "new", None);
        assert_eq!(
            ask_lever(&mut watcher, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn a_wal_write_can_invalidate_an_unstamped_foreground_export_even_after_its_startup_write() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let held = hold_export(&dir.0, "edited");
    fs::write(&db, b"data").unwrap();
    let stub = scripted_opencode(&dir.0, &data, Some(&wal))
        .env("OPENCODE_DB", db.to_str().unwrap())
        .env("STUB_TOUCH", wal.to_str().unwrap());
    let (_lever, mut watcher, _older) = watch_stalled_with(&dir.0, &data, stub);
    write_sessions_file(&data, &json!([session("old", 1), unstamped("edited")]));
    fs::write(&wal, b"first message").unwrap();
    let mut stale = wait_for_reader(&held);
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(
        &data,
        &json!([session("old", 1), unstamped("edited"), session("new", 2)]),
    );
    fs::write(&wal, b"archive").unwrap();
    stale.write_all(NONEMPTY).unwrap();
    drop(stale);
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_wal_archive_during_a_second_foreground_export_cannot_be_mistaken_for_startup() {
    for first_write_is_wal in [false, true] {
        let dir = TempDir::new();
        let db = dir.0.join("opencode.db");
        let wal = dir.0.join("opencode.db-wal");
        let data = dir.0.join("sessions");
        let held = hold_export(&dir.0, "edited");
        fs::write(&db, b"data").unwrap();
        let stub = opencode(&dir.0, &data).env("OPENCODE_DB", db.to_str().unwrap());
        let (lever, mut watcher, _older) = watch_stalled_with(&dir.0, &data, stub);
        write_sessions_file(&data, &json!([session("old", 1), unstamped("edited")]));
        let mut writer = File::create(&wal).unwrap();
        writer.write_all(b"first message").unwrap();
        let mut first = wait_for_reader(&held);
        if first_write_is_wal {
            writer.write_all(b"edit").unwrap();
        } else {
            fs::write(&db, b"edit").unwrap();
        }
        first.write_all(NONEMPTY).unwrap();
        drop(first);
        let mut second = wait_for_attempt(&held, 3);
        fs::remove_file(&held).unwrap();
        fs::write(&held, ARCHIVED).unwrap();
        write_sessions_file(
            &data,
            &json!([session("old", 1), unstamped("edited"), session("new", 2)]),
        );
        writer.write_all(b"archive").unwrap();
        second.write_all(NONEMPTY).unwrap();
        drop(second);
        expect_arrival(&mut watcher, "new", None);
        let mut client = handshake(&lever.person);
        let listed = ask_lever(&mut client, json!({"op":"list"}));
        assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    }
}

#[test]
fn a_new_thread_arrives_while_the_listing_and_both_exports_write_to_the_wal() {
    for new in [session("new", 2), unstamped("new")] {
        let dir = TempDir::new();
        let db = dir.0.join("opencode.db");
        let wal = dir.0.join("opencode.db-wal");
        let stub = opencode_writing_on_list(&dir.0, &db, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap());
        let (_lever, mut watcher, mut older) = watch_stalled_with(&dir.0, &db, stub);
        write_sessions_file(&db, &json!([session("old", 1), new]));
        expect_arrival(&mut watcher, "new", None);
        older.write_all(NONEMPTY).unwrap();
        drop(older);
        expect_arrival(&mut watcher, "old", None);
        let listed = ask_lever(&mut watcher, json!({"op":"list"}));
        assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    }
}

#[test]
fn publishing_a_stamped_session_keeps_the_wal_check_for_an_unstamped_session() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "growing");
    let stub = opencode_writing_on_list(&dir.0, &db, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap());
    let (lever, mut watcher, _older) = watch_stalled_with(&dir.0, &db, stub);
    write_sessions_file(&db, &json!([session("old", 1), unstamped("growing")]));
    let mut first = wait_for_reader(&held);
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    write_sessions_file(
        &db,
        &json!([session("old", 1), unstamped("growing"), session("new", 2)]),
    );
    let start = Instant::now();
    first.write_all(NONEMPTY).unwrap();
    drop(first);
    expect_arrival(&mut watcher, "new", None);
    expect_arrival(&mut watcher, "growing", None);
    assert!(start.elapsed() < Duration::from_secs(3));
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    let calls = fs::read_to_string(dir.0.join("exports.log")).unwrap();
    assert!(
        calls.lines().filter(|line| *line == "ses_growing").count() <= 3,
        "{calls}"
    );
}

#[test]
fn confirming_an_older_export_does_not_restart_an_unstamped_check_in_progress() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "growing");
    let stub = opencode_writing_on_list(&dir.0, &db, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap());
    let (lever, mut watcher, mut older) = watch_stalled_with(&dir.0, &db, stub);
    write_sessions_file(&db, &json!([session("old", 1), unstamped("growing")]));
    let mut first = wait_for_reader(&held);
    replace_with_fifo(&held);
    first.write_all(NONEMPTY).unwrap();
    drop(first);
    let mut second = wait_for_attempt(&held, 3);
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    std::thread::sleep(Duration::from_millis(150));
    let released = Instant::now();
    second.write_all(NONEMPTY).unwrap();
    drop(second);
    expect_arrival(&mut watcher, "old", None);
    expect_arrival(&mut watcher, "growing", None);
    assert!(released.elapsed() < Duration::from_secs(3), "{:?}", released.elapsed());
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_growing\nses_growing\nses_growing\n"
    );
}

#[test]
fn verifying_a_batch_of_unstamped_sessions_does_not_restart_the_rest_of_the_batch() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let stub = opencode_writing_on_list(&dir.0, &db, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap());
    let (lever, mut watcher, _older) = watch_stalled_with(&dir.0, &db, stub);
    let names = ["a", "b", "c", "d", "e"];
    let mut rows = vec![session("old", 1)];
    for name in names {
        fs::write(dir.0.join(format!("export-ses_{name}.json")), NONEMPTY).unwrap();
        rows.push(unstamped(name));
    }
    write_sessions_file(&db, &json!(rows));
    let mut titles = Vec::new();
    while titles.len() < names.len() {
        let update = read_frame(&mut watcher).unwrap();
        assert_eq!(update["event"], "thread-changes", "{update}");
        for row in update["threads"].as_array().unwrap() {
            titles.push(row["title"].as_str().unwrap().to_string());
        }
    }
    titles.sort();
    assert_eq!(titles, names);
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), names.len(), "{listed}");
    let calls = fs::read_to_string(dir.0.join("exports.log")).unwrap();
    for name in names {
        let id = format!("ses_{name}");
        assert!(calls.lines().filter(|line| *line == id).count() <= 3, "{calls}");
    }
}

#[test]
fn a_listing_that_writes_while_verifying_an_export_cannot_keep_restarting_itself() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let touch = dir.0.join("on-list");
    let held = hold_export(&dir.0, "edited");
    fs::write(&wal, b"").unwrap();
    std::os::unix::fs::symlink(&wal, &touch).unwrap();
    write_sessions_file(&db, &json!([session("edited", 1)]));
    let lever = opencode_writing_on_list(&dir.0, &db, &db, &touch).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut result = wait_for_reader(&held);
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([session("edited", 1)]));
    result.write_all(NONEMPTY).unwrap();
    drop(result);
    wait_until("a fresh listing", || count_lines(&wal) >= 4);
    std::thread::sleep(Duration::from_millis(600));
    let before = count_lines(&wal);
    assert!(before <= 12, "{before} listing calls");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count_lines(&wal), before);
    fs::remove_file(&touch).unwrap();
    write_sessions_file(&db, &json!([session("edited", 1)]));
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "edited", None);
}

#[test]
fn repeated_database_writes_cannot_keep_an_unstamped_foreground_result_spinning() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let data = dir.0.join("sessions");
    let touch = dir.0.join("startup");
    let exports = dir.0.join("exports.log");
    let held = hold_export(&dir.0, "old");
    fs::write(&db, b"data").unwrap();
    std::os::unix::fs::symlink(&db, &touch).unwrap();
    fs::write(dir.0.join("export-ses_busy.json"), NONEMPTY).unwrap();
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&data, &json!([session("old", 1), unstamped("busy")]));
    let lever = opencode(&dir.0, &data)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .env("STUB_TOUCH", touch.to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let _older = wait_for_reader(&held);
    wait_until("the first foreground recheck", || count_lines(&exports) >= 3);
    std::thread::sleep(Duration::from_millis(600));
    let before = count_lines(&exports);
    assert!(before <= 6, "{before} exports");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count_lines(&exports), before);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"list"}))["threads"], json!([]));
    write_sessions_file(&data, &json!([session("old", 1), unstamped("busy"), session("new", 3)]));
    fs::write(&db, b"new session").unwrap();
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "new", None);
    fs::remove_file(&touch).unwrap();
    watcher.set_read_timeout(Some(Duration::from_secs(7))).unwrap();
    expect_arrival(&mut watcher, "busy", None);
}

#[test]
fn finishing_an_older_export_does_not_report_an_unchanged_unstamped_session_again() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let mut client = handshake(&lever.person);
    let mut new = unstamped("new");
    write_sessions_file(&db, &json!([session("old", 1), new]));
    let id = expect_arrival(&mut watcher, "new", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    let updated = listed["threads"][0]["updated"].as_i64().unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    new["title"] = json!("Renamed");
    write_sessions_file(&db, &json!([session("old", 1), new]));
    assert_eq!(expect_arrival(&mut watcher, "Renamed", None), id);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    let rows = listed["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let row = rows.iter().find(|row| row["thread"] == id).unwrap();
    assert_eq!(row["updated"], updated);
    new["updated_at"] = json!("2090-01-01T00:00:00Z");
    write_sessions_file(&db, &json!([session("old", 1), new]));
    assert_eq!(expect_arrival(&mut watcher, "Renamed", None), id);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"][0]["thread"], id);
    assert!(listed["threads"][0]["updated"].as_i64().unwrap() > updated);
}

#[test]
fn a_session_that_keeps_updating_appears_while_an_older_export_is_stalled() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "live");
    let (lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let written = Instant::now();
    write_sessions_file(&db, &json!([session("old", 1), session("live", 2)]));
    for n in 2..=3 {
        let mut out = wait_for_attempt(&held, n);
        std::thread::sleep(Duration::from_millis(300));
        let mut live = session("live", n + 1);
        live["title"] = json!(format!("edit {n}"));
        write_sessions_file(&db, &json!([session("old", 1), live]));
        serde_json::to_writer(
            &mut out,
            &json!({"info":{"title":format!("edit {}", n-1)},"messages":[{}]}),
        )
        .unwrap();
    }
    let id = expect_arrival(&mut watcher, "edit 3", None);
    assert!(written.elapsed() < Duration::from_secs(3));
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["threads"][0]["thread"], id);
    assert_eq!(listed["threads"][0]["title"], "edit 3");
    assert_eq!(listed["threads"][0]["updated"], 1_775_815_440);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_live\nses_live\n"
    );
}

fn hold_active_export(dir: &Path, write_during_confirmation: bool) -> (RunningLever, UnixStream, File, File) {
    let db = dir.join("opencode.db");
    let held = hold_export(dir, "edited");
    let (lever, watcher, older) = watch_stalled_session(dir, &db);
    let snapshot = |minute| json!([session("old", 1), session("edited", minute)]);
    write_sessions_file(&db, &snapshot(2));
    let mut first = wait_for_reader(&held);
    replace_with_fifo(&held);
    write_sessions_file(&db, &snapshot(3));
    first.write_all(NONEMPTY).unwrap();
    drop(first);
    let mut second = wait_for_reader(&held);
    if !write_during_confirmation {
        return (lever, watcher, older, second);
    }
    replace_with_fifo(&held);
    replace_with_fifo(&db);
    second.write_all(NONEMPTY).unwrap();
    drop(second);
    let reply = hold_listing_reply(&db, &snapshot(4));
    write_sessions_file(&db, &snapshot(5));
    let mut client = handshake(&lever.person);
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    drop(reply);
    let third = wait_for_reader(&held);
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    (lever, watcher, older, third)
}

#[test]
fn alternating_writes_during_exports_and_listing_cannot_restart_confirmation() {
    let dir = TempDir::new();
    let (lever, mut watcher, mut older, mut third) = hold_active_export(&dir.0, true);
    write_sessions_file(
        &dir.0.join("opencode.db"),
        &json!([session("old", 1), session("edited", 6)]),
    );
    third.write_all(NONEMPTY).unwrap();
    drop(third);
    let id = expect_arrival(&mut watcher, "edited", None);
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["threads"][0]["thread"], id);
    assert_eq!(listed["threads"][0]["updated"], 1_775_815_560);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 4);
}

fn reject_conflicting_export(write_during_confirmation: bool) {
    for current in [Some(CHILD), Some(EMPTY), Some(ARCHIVED), None] {
        let dir = TempDir::new();
        let db = dir.0.join("opencode.db");
        let held = dir.0.join("export-ses_edited.json");
        let (_lever, mut watcher, mut older, mut result) = hold_active_export(&dir.0, write_during_confirmation);
        let mut latest = vec![session("old", 1), session("new", 7)];
        if current.is_some() {
            latest.push(session("edited", 6));
        }
        fs::remove_file(&held).unwrap();
        fs::write(&held, current.unwrap_or(NONEMPTY)).unwrap();
        write_sessions_file(&db, &json!(latest));
        result.write_all(current.unwrap_or(NONEMPTY)).unwrap();
        drop(result);
        expect_arrival(&mut watcher, "new", None);
        older.write_all(NONEMPTY).unwrap();
        drop(older);
        expect_arrival(&mut watcher, "old", None);
        let listed = ask_lever(&mut watcher, json!({"op":"list"}));
        assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    }
}

#[test]
fn a_conflicting_second_export_or_a_missing_session_cannot_confirm_an_active_thread() {
    reject_conflicting_export(false);
}

#[test]
fn alternating_writes_cannot_hide_a_conflicting_export_or_a_missing_session() {
    reject_conflicting_export(true);
}

#[test]
fn a_session_that_keeps_updating_can_be_confirmed_while_it_is_active() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "live");
    let exports = dir.0.join("exports.log");
    write_sessions_file(&db, &json!([session("live", 1)]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    for n in 1..=2 {
        let mut out = wait_for_attempt(&held, n);
        std::thread::sleep(Duration::from_millis(650));
        let mut live = session("live", n + 1);
        live["title"] = json!(format!("edit {n}"));
        write_sessions_file(&db, &json!([live]));
        serde_json::to_writer(
            &mut out,
            &json!({"info":{"title":format!("edit {}", n-1)},"messages":[{}]}),
        )
        .unwrap();
    }
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "edit 2", None);
    assert_eq!(count_lines(&exports), 2);
}

#[test]
fn an_unstamped_confirmation_uses_the_fresh_export_title() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "live");
    let exports = dir.0.join("exports.log");
    write_sessions_file(&db, &json!([{"session_id":"ses_live", "cwd":"/tmp"}]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    for (n, title) in [(1, "Starting"), (2, "Fresh title")] {
        let mut out = wait_for_attempt(&held, n);
        std::thread::sleep(Duration::from_millis(650));
        serde_json::to_writer(&mut out, &json!({"info":{"title":title},"messages":[{}]})).unwrap();
    }
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "Fresh title", None);
    assert_eq!(count_lines(&exports), 2);
}

#[test]
fn a_delayed_export_only_classifies_the_stamp_it_started_with() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let held = dir.0.join("export-ses_old.json");
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([session("old", 3), session("new", 2)]));
    expect_arrival(&mut watcher, "new", None);
    older.write_all(ARCHIVED).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_new\nses_old\n"
    );
}

#[test]
fn a_new_session_during_a_delayed_live_listing_of_only_owned_sessions_is_seen() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    fs::write(&db, b"initial").unwrap();
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&data, &json!([]));
    let lever = opencode(&dir.0, &data)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "Keep working");
    read_until(&mut peer, |f| f["event"] == "text");
    let mut watcher = handshake(&lever.surface);
    let initial = ask_lever(&mut watcher, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"][0]["thread"], thread);
    let mut client = handshake(&lever.person);
    let snapshot = json!([session("owned", 1)]);
    std::thread::sleep(Duration::from_millis(750));
    replace_with_fifo(&data);
    fs::write(&wal, b"first change").unwrap();
    for _ in 0..5 {
        let mut reply = wait_for_reader(&data);
        replace_with_fifo(&data);
        write_during_request(&wal, &mut client);
        serde_json::to_writer(&mut reply, &snapshot).unwrap();
    }
    let before = Instant::now();
    std::thread::sleep(Duration::from_secs(2));
    let mut delayed = wait_for_reader(&data);
    assert!(before.elapsed() >= Duration::from_secs(4));
    write_sessions_file(&data, &json!([session("owned", 1), session("new", 2)]));
    fs::write(&wal, b"new session").unwrap();
    assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
    serde_json::to_writer(&mut delayed, &snapshot).unwrap();
    drop(delayed);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "new", Some(&thread));
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(dir.0.join("exports.log")).unwrap(), "ses_new\n");
}

#[test]
fn a_live_list_excludes_non_threads_and_retries_a_failed_export_without_blocking_stop() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "old");
    for (name, export) in [
        ("new", NONEMPTY),
        ("child", CHILD),
        ("empty", EMPTY),
        ("archived", ARCHIVED),
        ("owned", NONEMPTY),
    ] {
        fs::write(dir.0.join(format!("export-ses_{name}.json")), export).unwrap();
    }
    write_sessions_file(&db, &json!([]));
    let lever = opencode(&dir.0, &db)
        .env("STUB_TOUCH", dir.0.join("opencode.db-wal").to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Keep working");
    read_until(&mut peer, |f| f["event"] == "text");
    let mut watcher = handshake(&lever.surface);
    let initial = ask_lever(&mut watcher, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"][0]["thread"], thread);
    write_sessions_file(&db, &json!([session("old", 1)]));
    let older = wait_for_reader(&held);
    write_sessions_file(
        &db,
        &json!([
            session("old", 1),
            session("child", 2),
            session("empty", 3),
            session("archived", 4),
            session("owned", 5),
            session("new", 6)
        ]),
    );
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "new", Some(&thread));

    let mut control = handshake(&lever.person);
    let started = Instant::now();
    assert_eq!(ask_lever(&mut control, json!({"op":"status"}))["reply"], "status");
    assert_eq!(
        ask_lever(&mut control, json!({"op":"stop","thread":thread,"turn":turn}))["reply"],
        "ok"
    );
    assert_eq!(
        turn_events(&mut peer, &thread, turn).last().unwrap()["event"],
        "stopped"
    );
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(1), "status and Stop took {elapsed:?}");

    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    let released = Instant::now();
    drop(older);
    watcher.set_read_timeout(Some(Duration::from_secs(9))).unwrap();
    expect_arrival(&mut watcher, "old", Some(&thread));
    assert!(released.elapsed() >= Duration::from_secs(5));
    let listed = ask_lever(&mut control, json!({"op":"list"}));
    let rows = listed["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{listed}");
    assert!(rows.iter().any(|row| row["thread"] == thread));
    assert!(rows.iter().any(|row| row["title"] == "new"));
    assert!(rows.iter().any(|row| row["title"] == "old"));

    let listings = dir.0.join("listings");
    std::thread::sleep(Duration::from_millis(300));
    let settled = count_lines(&listings);
    assert!((1..=12).contains(&settled), "listed {settled} times");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count_lines(&listings), settled);
    let exports = fs::read_to_string(dir.0.join("exports.log")).unwrap();
    let mut ids: Vec<_> = exports.lines().collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        [
            "ses_archived",
            "ses_child",
            "ses_empty",
            "ses_new",
            "ses_old",
            "ses_old"
        ]
    );
}

fn watch_two_stalls(dir: &Path, db: &Path) -> (RunningLever, UnixStream, File, PathBuf) {
    let second = hold_export(dir, "second");
    let (lever, mut watcher, older) = watch_stalled_session(dir, db);
    write_sessions_file(db, &json!([session("old", 1), session("second", 2)]));
    let mut short = wait_for_reader(&second);
    write_sessions_file(db, &json!([session("old", 1), session("second", 2), session("new", 3)]));
    watcher.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        short.write_all(NONEMPTY).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    (lever, watcher, older, second)
}

#[test]
fn a_changing_interrupted_export_cannot_hide_an_untried_session_behind_it() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "live");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let listing = |minute| json!([session("old", 1), session("live", minute), session("new", 2)]);
    write_sessions_file(&db, &listing(3));
    let mut live = wait_for_reader(&held);
    write_sessions_file(&db, &listing(4));
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        live.write_all(NONEMPTY).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    let calls = fs::read_to_string(dir.0.join("exports.log")).unwrap();
    assert!(calls.starts_with("ses_old\nses_live\nses_new\n"), "{calls}");
}

#[test]
fn two_stalled_exports_leave_room_for_a_new_session_without_running_three_at_once() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, mut older, second) = watch_two_stalls(&dir.0, &db);
    fs::remove_file(&second).unwrap();
    fs::write(&second, NONEMPTY).unwrap();
    write_sessions_file(
        &db,
        &json!([session("old", 1), session("second", 4), session("new", 3)]),
    );
    expect_arrival(&mut watcher, "second", None);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
}

fn replace_with_fifo(db: &Path) {
    let fifo = db.with_extension("fifo");
    mkfifoat(CWD, &fifo, Mode::RUSR | Mode::WUSR).unwrap();
    fs::rename(&fifo, db).unwrap();
}

fn hold_listing_reply(data: &Path, snapshot: &Value) -> File {
    let mut first = wait_for_reader(data);
    replace_with_fifo(data);
    serde_json::to_writer(&mut first, snapshot).unwrap();
    drop(first);
    let mut second = wait_for_reader(data);
    serde_json::to_writer(&mut second, snapshot).unwrap();
    second
}

fn write_during_request(wal: &Path, client: &mut UnixStream) {
    for n in 0..4 {
        fs::write(wal, [n]).unwrap();
        assert_eq!(ask_lever(client, json!({"op":"status"}))["reply"], "status");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn watch_until_reconciliation(dir: &Path) -> (RunningLever, UnixStream, File, File) {
    let db = dir.join("opencode.db");
    let wal = dir.join("opencode.db-wal");
    let data = dir.join("sessions");
    let snapshot = json!([session("old", 1)]);
    fs::write(&db, b"data").unwrap();
    let stub = opencode(dir, &data).env("OPENCODE_DB", db.to_str().unwrap());
    let (lever, watcher, older) = watch_stalled_with(dir, &data, stub);
    let mut client = handshake(&lever.person);
    std::thread::sleep(Duration::from_millis(750));
    replace_with_fifo(&data);
    fs::write(&wal, b"begin").unwrap();
    let delayed = hold_reconciliation(&data, &wal, &snapshot, &mut client);
    (lever, watcher, older, delayed)
}

fn hold_reconciliation(data: &Path, wal: &Path, snapshot: &Value, client: &mut UnixStream) -> File {
    for _ in 0..4 {
        let reply = hold_listing_reply(data, snapshot);
        replace_with_fifo(data);
        write_during_request(wal, client);
        drop(reply);
    }
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(600));
    let delayed = hold_listing_reply(data, snapshot);
    assert!(started.elapsed() >= Duration::from_secs(4));
    delayed
}

fn finish_reconciliation(dir: &Path, snapshot: &Value, client: &mut UnixStream, delayed: File, dirty: bool) {
    let data = dir.join("sessions");
    let wal = dir.join("opencode.db-wal");
    let listings = dir.join("listings");
    replace_with_fifo(&data);
    let before = count_lines(&listings);
    if dirty {
        write_during_request(&wal, client);
    }
    drop(delayed);
    if dirty {
        let last = hold_listing_reply(&data, snapshot);
        replace_with_fifo(&data);
        write_during_request(&wal, client);
        drop(last);
    }
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(ask_lever(client, json!({"op":"list"}))["threads"], json!([]));
    assert_eq!(count_lines(&listings), before + if dirty { 3 } else { 1 });
    assert_eq!(
        open(
            &data,
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty()
        )
        .unwrap_err(),
        rustix::io::Errno::NXIO
    );
}

fn watch_through_reconciliation(dir: &Path, dirty: bool) -> (RunningLever, UnixStream, File) {
    let (lever, watcher, older, delayed) = watch_until_reconciliation(dir);
    let mut client = handshake(&lever.person);
    finish_reconciliation(dir, &json!([session("old", 1)]), &mut client, delayed, dirty);
    (lever, watcher, older)
}

#[test]
fn a_new_session_arriving_during_the_delayed_listing_does_not_wait_for_the_stalled_export() {
    let dir = TempDir::new();
    let (lever, watcher, older, delayed) = watch_until_reconciliation(&dir.0);
    let mut client = handshake(&lever.person);
    let data = dir.0.join("sessions");
    write_sessions_file(&data, &json!([session("old", 1), session("new", 2)]));
    let replacement = dir.0.join("replacement");
    fs::write(&replacement, b"new database").unwrap();
    fs::rename(replacement, dir.0.join("opencode.db")).unwrap();
    fs::write(dir.0.join("opencode.db-wal"), b"new log entry").unwrap();
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    drop(delayed);
    expect_new_then_old(&dir.0, watcher, older, client);
}

fn expect_new_then_old(dir: &Path, mut watcher: UnixStream, mut older: File, mut client: UnixStream) {
    let id = expect_arrival(&mut watcher, "new", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["thread"], id);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(
        fs::read_to_string(dir.join("exports.log")).unwrap(),
        "ses_old\nses_new\n"
    );
}

#[test]
fn a_new_write_during_an_independent_listing_after_reconciliation_brings_a_fresh_listing() {
    new_session_after_reconciliation(false);
}

#[test]
fn a_busy_reconciliation_still_allows_a_fresh_listing_for_an_independent_burst() {
    new_session_after_reconciliation(true);
}

fn new_session_after_reconciliation(dirty: bool) {
    let dir = TempDir::new();
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let (lever, watcher, older) = watch_through_reconciliation(&dir.0, dirty);
    let mut client = handshake(&lever.person);
    fs::write(&wal, b"independent").unwrap();
    let reply = hold_listing_reply(&data, &json!([session("old", 1)]));
    write_sessions_file(&data, &json!([session("old", 1), session("new", 2)]));
    write_during_request(&wal, &mut client);
    drop(reply);
    expect_new_then_old(&dir.0, watcher, older, client);
}

#[test]
fn writes_during_confirmation_after_reconciliation_cannot_strand_an_interrupted_export() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let old = hold_export(&dir.0, "old");
    let mid = hold_export(&dir.0, "mid");
    fs::write(&db, b"data").unwrap();
    write_sessions_file(&data, &json!([unstamped("old")]));
    let lever = opencode(&dir.0, &data)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut client = handshake(&lever.person);
    let mut older = wait_for_reader(&old);
    let snapshot = json!([unstamped("old"), session("mid", 2)]);
    write_sessions_file(&data, &snapshot);
    fs::write(&db, b"new session").unwrap();
    let interrupted = wait_for_reader(&mid);
    fs::remove_file(&mid).unwrap();
    fs::write(&mid, NONEMPTY).unwrap();
    replace_with_fifo(&data);
    fs::write(&wal, b"begin").unwrap();
    wait_for_export_end(interrupted);
    let delayed = hold_reconciliation(&data, &wal, &snapshot, &mut client);
    finish_reconciliation(&dir.0, &snapshot, &mut client, delayed, true);

    fs::remove_file(&old).unwrap();
    fs::write(&old, NONEMPTY).unwrap();
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    let confirming = hold_listing_reply(&data, &snapshot);
    replace_with_fifo(&data);
    write_during_request(&wal, &mut client);
    drop(confirming);
    let relisted = hold_listing_reply(&data, &snapshot);
    write_sessions_file(&data, &snapshot);
    write_during_request(&wal, &mut client);
    drop(relisted);

    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "mid", None);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(
        ask_lever(&mut client, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_mid\nses_old\nses_mid\nses_old\n"
    );
}

#[test]
fn a_new_session_during_the_listing_for_a_retry_appears_before_the_retry_ends() {
    let dir = TempDir::new();
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let snapshot = json!([session("old", 1)]);
    let (lever, mut watcher, mut older) = watch_through_reconciliation(&dir.0, true);
    let mut client = handshake(&lever.person);
    older.write_all(b"invalid").unwrap();
    drop(older);
    let failure = hold_listing_reply(&data, &snapshot);
    replace_with_fifo(&data);
    write_during_request(&wal, &mut client);
    drop(failure);

    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let listed = hold_listing_reply(&data, &snapshot);
    assert!(started.elapsed() >= Duration::from_secs(4));
    write_sessions_file(&data, &json!([session("old", 1), session("new", 2)]));
    fs::write(&wal, b"new session").unwrap();
    assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
    drop(listed);
    let mut retry = wait_for_attempt(&dir.0.join("export-ses_old.json"), 2);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let id = expect_arrival(&mut watcher, "new", None);
    let rows = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(rows["threads"].as_array().unwrap().len(), 1);
    assert_eq!(rows["threads"][0]["thread"], id);
    retry.write_all(NONEMPTY).unwrap();
    drop(retry);
    expect_arrival(&mut watcher, "old", None);
}

#[test]
fn a_new_session_during_the_retry_of_a_stalled_export_gets_a_fresh_listing() {
    let dir = TempDir::new();
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let (lever, mut watcher, mut older) = watch_through_reconciliation(&dir.0, true);
    let mut client = handshake(&lever.person);
    let script = dir.0.join("script.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&script).unwrap()).unwrap();
    settings["touch_on_start"] = json!(wal);
    write_script(&dir.0, &settings);
    write_sessions_file(&data, &json!([session("old", 1)]));
    let listings = dir.0.join("listings");
    let before = count_lines(&listings);
    older.write_all(b"invalid").unwrap();
    drop(older);

    wait_until("a listing after the failure", || count_lines(&listings) > before);
    std::thread::sleep(Duration::from_secs(1));
    let mut retry = wait_for_attempt(&dir.0.join("export-ses_old.json"), 2);
    let started = Instant::now();
    write_sessions_file(&data, &json!([session("old", 1), session("new", 2)]));
    fs::write(&wal, b"new session").unwrap();
    assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
    assert!(started.elapsed() < Duration::from_millis(500));
    expect_arrival(&mut watcher, "new", None);
    retry.write_all(NONEMPTY).unwrap();
    drop(retry);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_old\nses_new\n"
    );
}

#[test]
fn a_retry_after_reconciliation_can_finish_checking_its_stamp_without_another_write() {
    let dir = TempDir::new();
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let snapshot = json!([session("old", 1)]);
    let (lever, mut watcher, mut older) = watch_through_reconciliation(&dir.0, true);
    let mut client = handshake(&lever.person);
    older.write_all(b"invalid").unwrap();
    drop(older);
    let failed = hold_listing_reply(&data, &snapshot);
    write_sessions_file(&data, &snapshot);
    write_during_request(&wal, &mut client);
    drop(failed);
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(600));
    let mut retry = wait_for_attempt(&dir.0.join("export-ses_old.json"), 2);
    assert!(started.elapsed() >= Duration::from_secs(4));
    replace_with_fifo(&data);
    write_during_request(&wal, &mut client);
    retry.write_all(NONEMPTY).unwrap();
    drop(retry);
    let reply = hold_listing_reply(&data, &snapshot);
    write_sessions_file(&data, &snapshot);
    write_during_request(&wal, &mut client);
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    drop(reply);
    let id = expect_arrival(&mut watcher, "old", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["thread"], id);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 2);
}

fn confirm_during_other_writes(stalled: bool, updating: bool, delayed: [bool; 2]) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let held = hold_export(&dir.0, "edited");
    let mut snapshot = vec![session("edited", 2)];
    fs::write(&db, b"data").unwrap();
    let stub = opencode(&dir.0, &data).env("OPENCODE_DB", db.to_str().unwrap());
    let (lever, mut watcher, _older) = if stalled {
        let (lever, watcher, older) = watch_stalled_with(&dir.0, &data, stub);
        snapshot.push(session("old", 1));
        (lever, watcher, Some(older))
    } else {
        write_sessions_file(&data, &json!([]));
        let lever = stub.start(&dir.0, my_uid());
        let watcher = watch_empty(&lever);
        (lever, watcher, None)
    };
    let mut client = handshake(&lever.person);
    let written = Instant::now();
    let mut snapshot = json!(snapshot);
    write_sessions_file(&data, &snapshot);
    fs::write(&wal, b"new session").unwrap();
    let out = wait_for_reader(&held);
    replace_with_fifo(&data);
    let finish = |mut out: File, snapshot: &Value, delay: bool, client: &mut UnixStream| {
        write_during_request(&wal, client);
        let during = delay.then(|| {
            let reply = hold_listing_reply(&data, snapshot);
            replace_with_fifo(&data);
            reply
        });
        out.write_all(NONEMPTY).unwrap();
        drop(out);
        drop(during);
    };
    finish(out, &snapshot, delayed[0], &mut client);
    for minute in 3..=4 {
        if updating {
            snapshot[0] = session("edited", minute);
        }
        let reply = hold_listing_reply(&data, &snapshot);
        replace_with_fifo(&data);
        write_during_request(&wal, &mut client);
        assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
        drop(reply);
        if updating && minute == 3 {
            finish(wait_for_reader(&held), &snapshot, delayed[1], &mut client);
        }
    }
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let id = expect_arrival(&mut watcher, "edited", None);
    assert!(written.elapsed() < Duration::from_secs(3));
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["threads"][0]["thread"], id);
    if updating {
        assert_eq!(listed["threads"][0]["updated"], 1_775_815_440);
    }
    assert_eq!(
        count_lines(&dir.0.join("exports.log")),
        1 + usize::from(stalled) + usize::from(updating)
    );
}

#[test]
fn recurring_writes_during_fresh_listings_cannot_hide_a_stamped_session() {
    confirm_during_other_writes(false, false, [false; 2]);
}

#[test]
fn recurring_writes_during_fresh_listings_cannot_hide_a_stamped_session_behind_a_stalled_export() {
    confirm_during_other_writes(true, false, [false; 2]);
}

#[test]
fn a_session_can_keep_updating_during_both_exports_and_their_fresh_listings() {
    confirm_during_other_writes(true, true, [false; 2]);
    confirm_during_other_writes(false, true, [false; 2]);
}

#[test]
fn matching_exports_that_finish_in_the_background_can_confirm_an_updating_session() {
    confirm_during_other_writes(false, true, [true; 2]);
}

#[test]
fn moving_between_foreground_and_background_keeps_the_first_matching_export() {
    for delayed in [[false, true], [true, false]] {
        confirm_during_other_writes(false, true, delayed);
    }
}

#[test]
fn the_second_fresh_listing_can_invalidate_one_result_while_confirming_another() {
    for current in [Some(CHILD), Some(EMPTY), Some(ARCHIVED), None] {
        let dir = TempDir::new();
        let db = dir.0.join("opencode.db");
        let wal = dir.0.join("opencode.db-wal");
        let data = dir.0.join("sessions");
        let held = hold_export(&dir.0, "edited");
        fs::write(&db, b"data").unwrap();
        let stub = opencode(&dir.0, &data).env("OPENCODE_DB", db.to_str().unwrap());
        let (lever, mut watcher, mut older) = watch_stalled_with(&dir.0, &data, stub);
        let mut client = handshake(&lever.person);
        let snapshot = json!([session("old", 1), session("edited", 2), session("new", 5)]);
        write_sessions_file(&data, &snapshot);
        fs::write(&wal, b"new sessions").unwrap();
        let mut stale = wait_for_reader(&held);
        replace_with_fifo(&data);
        fs::write(&wal, b"other session").unwrap();
        stale.write_all(NONEMPTY).unwrap();
        drop(stale);
        let first = hold_listing_reply(&data, &snapshot);
        replace_with_fifo(&data);
        write_during_request(&wal, &mut client);
        drop(first);
        let mut latest = vec![session("old", 1), session("new", 5)];
        if current.is_some() {
            latest.push(session("edited", 4));
        }
        fs::remove_file(&held).unwrap();
        fs::write(&held, current.unwrap_or(NONEMPTY)).unwrap();
        let second = hold_listing_reply(&data, &json!(latest));
        write_sessions_file(&data, &json!(latest));
        write_during_request(&wal, &mut client);
        assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
        drop(second);
        expect_arrival(&mut watcher, "new", None);
        assert_eq!(
            ask_lever(&mut client, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        older.write_all(NONEMPTY).unwrap();
        drop(older);
        expect_arrival(&mut watcher, "old", None);
        let listed = ask_lever(&mut client, json!({"op":"list"}));
        assert_eq!(listed["threads"].as_array().unwrap().len(), 2, "{listed}");
    }
}

#[test]
fn a_first_arrival_uses_the_stamp_and_title_from_after_a_concurrent_listing_write() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let mut stale = session("new", 2);
    stale["title"] = json!("old title");
    let snapshot = json!([session("old", 1), stale]);
    replace_with_fifo(&db);
    let second = hold_listing_reply(&db, &snapshot);
    write_sessions_file(&db, &json!([session("old", 1), session("new", 3)]));
    drop(second);
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list"}))["threads"][0]["updated"],
        1_775_815_380
    );
}

#[test]
fn a_slow_listing_that_writes_on_every_reply_can_confirm_a_new_session() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    fs::write(&db, b"data").unwrap();
    let stub = opencode_writing_on_list(&dir.0, &data, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap());
    let (lever, mut watcher, _older) = watch_stalled_with(&dir.0, &data, stub);
    let mut client = handshake(&lever.person);
    let snapshot = json!([session("old", 1), session("new", 2)]);
    replace_with_fifo(&data);
    let written = Instant::now();
    fs::write(&wal, b"first message").unwrap();
    for _ in 0..3 {
        let reply = hold_listing_reply(&data, &snapshot);
        replace_with_fifo(&data);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
        drop(reply);
    }
    expect_arrival(&mut watcher, "new", None);
    assert!(written.elapsed() < Duration::from_secs(3), "{:?}", written.elapsed());
    assert_eq!(count_lines(&dir.0.join("exports.log")), 2);
}

#[test]
fn a_second_listing_for_a_stamped_session_does_not_hold_back_an_unstamped_neighbor() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let held = hold_export(&dir.0, "growing");
    fs::write(&db, b"data").unwrap();
    let stub = opencode_writing_on_list(&dir.0, &data, &db, &wal).env("STUB_TOUCH", wal.to_str().unwrap());
    let (lever, mut watcher, mut older) = watch_stalled_with(&dir.0, &data, stub);
    let snapshot = json!([session("old", 1), unstamped("growing")]);
    write_sessions_file(&data, &snapshot);
    fs::write(&wal, b"first message").unwrap();
    for attempt in 2..=3 {
        let mut result = wait_for_attempt(&held, attempt);
        replace_with_fifo(&held);
        result.write_all(NONEMPTY).unwrap();
    }
    let mut result = wait_for_attempt(&held, 4);
    replace_with_fifo(&data);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    std::thread::sleep(Duration::from_millis(150));
    result.write_all(NONEMPTY).unwrap();
    drop(result);
    let first = hold_listing_reply(&data, &snapshot);
    replace_with_fifo(&data);
    drop(first);
    let second = hold_listing_reply(&data, &snapshot);
    expect_arrival(&mut watcher, "growing", None);
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    write_sessions_file(&data, &snapshot);
    drop(second);
    expect_arrival(&mut watcher, "old", None);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 4);
}

#[test]
fn a_wal_archive_during_a_verification_listing_survives_the_listings_own_write() {
    wal_archive_during_verification(|wal, _| fs::write(wal, b"archive").unwrap());
}

#[test]
fn an_archive_can_replace_a_verification_listings_write_without_shortening_the_wal() {
    wal_archive_during_verification(|wal, touch| {
        fs::remove_file(touch).unwrap();
        let mut bytes = fs::read(wal).unwrap();
        bytes[..7].copy_from_slice(b"archive");
        fs::write(wal, bytes).unwrap();
    });
    wal_archive_during_verification(|wal, touch| {
        fs::remove_file(touch).unwrap();
        let mut log = fs::OpenOptions::new().append(true).open(wal).unwrap();
        log.write_all(b"archive").unwrap();
    });
}

fn wal_archive_during_verification(archive: impl FnOnce(&Path, &Path)) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let touch = dir.0.join("on-list");
    std::os::unix::fs::symlink(&wal, &touch).unwrap();
    let data = dir.0.join("sessions");
    let held = hold_export(&dir.0, "edited");
    fs::write(&db, b"data").unwrap();
    let stub = opencode_writing_on_list(&dir.0, &data, &db, &touch).env("STUB_TOUCH", wal.to_str().unwrap());
    let (lever, mut watcher, _older) = watch_stalled_with(&dir.0, &data, stub);
    let snapshot = json!([session("old", 1), session("edited", 2)]);
    write_sessions_file(&data, &snapshot);
    fs::write(&wal, b"first message").unwrap();
    let mut result = wait_for_reader(&held);
    replace_with_fifo(&data);
    result.write_all(NONEMPTY).unwrap();
    drop(result);
    let second = hold_listing_reply(&data, &snapshot);
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(
        &data,
        &json!([session("old", 1), session("edited", 3), session("new", 4)]),
    );
    archive(&wal, &touch);
    let mut client = handshake(&lever.person);
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    drop(second);
    expect_arrival(&mut watcher, "new", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
}

#[test]
fn a_write_during_the_listing_that_checks_a_foreground_export_invalidates_its_snapshot() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "edited");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let snapshot = json!([session("old", 1), session("edited", 2)]);
    write_sessions_file(&db, &snapshot);
    let mut result = wait_for_reader(&held);
    replace_with_fifo(&db);
    result.write_all(NONEMPTY).unwrap();
    drop(result);
    let second = hold_listing_reply(&db, &snapshot);
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(
        &db,
        &json!([session("old", 1), session("edited", 3), session("new", 4)]),
    );
    drop(second);
    expect_arrival(&mut watcher, "new", None);
}

fn archive_during_listing(live: bool) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "old");
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let owned = live.then(|| {
        let (thread, _) = send(&mut peer, None, "Keep working");
        read_until(&mut peer, |f| f["event"] == "text");
        thread
    });
    let mut watcher = handshake(&lever.surface);
    let initial = ask_lever(&mut watcher, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"].as_array().unwrap().len(), usize::from(live));
    let snapshot = json!([session("old", 1)]);
    write_sessions_file(&db, &snapshot);
    let mut older = wait_for_reader(&held);
    replace_with_fifo(&db);
    let mut listing = wait_for_reader(&db);
    if !live {
        replace_with_fifo(&db);
        serde_json::to_writer(&mut listing, &snapshot).unwrap();
        drop(listing);
        listing = wait_for_reader(&db);
    }
    serde_json::to_writer(&mut listing, &snapshot).unwrap();
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(&db, &json!([session("old", 3), session("new", 2)]));
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    std::thread::sleep(Duration::from_millis(400));
    drop(listing);

    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "new", owned.as_deref());
    let listed = ask_lever(&mut peer, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), usize::from(live) + 1);
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_old\nses_new\n"
    );
}

#[test]
fn a_one_shot_listing_started_before_export_completion_cannot_restore_an_archived_session() {
    archive_during_listing(false);
}

#[test]
fn a_live_listing_started_before_export_completion_cannot_restore_an_archived_session() {
    archive_during_listing(true);
}

#[test]
fn two_slow_empty_exports_without_update_stamps_settle_until_another_write() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let first = hold_export(&dir.0, "first");
    let second = hold_export(&dir.0, "second");
    let sessions = json!([unstamped("first"), unstamped("second")]);
    write_sessions_file(&db, &sessions);
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut a = wait_for_reader(&first);
    let mut b = wait_for_reader(&second);
    std::thread::sleep(Duration::from_millis(300));
    a.write_all(EMPTY).unwrap();
    drop(a);
    std::thread::sleep(Duration::from_millis(500));
    b.write_all(EMPTY).unwrap();
    drop(b);
    std::thread::sleep(Duration::from_millis(1100));
    let listings = dir.0.join("listings");
    let settled = count_lines(&listings);
    assert!((2..=4).contains(&settled), "listed {settled} times");
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_first\nses_second\n"
    );
    for _ in 0..32 {
        drop(File::open(&db).unwrap());
        drop(fs::OpenOptions::new().write(true).open(&db).unwrap());
    }
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(count_lines(&listings), settled);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 2);

    fs::remove_file(&first).unwrap();
    fs::remove_file(&second).unwrap();
    fs::write(&first, NONEMPTY).unwrap();
    fs::write(&second, EMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "first", None);
}

fn hold_until_interrupted(full: &Path, other: &Path, wal: &Path, n: usize) -> File {
    let response = wait_for_attempt(full, n);
    std::thread::sleep(Duration::from_millis(700));
    fs::write(wal, b"write").unwrap();
    wait_for_interruption(other, n + 1);
    response
}

fn wait_for_interruption(fifo: &Path, attempt: usize) {
    wait_for_export_end(wait_for_attempt(fifo, attempt));
}

fn wait_for_export_end(mut short: File) {
    wait_until("the interrupted export to stop", || {
        short
            .write_all(b" ")
            .is_err_and(|err| err.kind() == std::io::ErrorKind::BrokenPipe)
    });
}

fn watch_interrupted_rechecks(dir: &Path, db: &Path) -> (RunningLever, UnixStream, PathBuf, PathBuf) {
    let wal = dir.join("opencode.db-wal");
    let first = hold_export(dir, "first");
    let second = hold_export(dir, "second");
    let sessions = json!([unstamped("first"), unstamped("second")]);
    write_sessions_file(db, &sessions);
    let lever = opencode(dir, db).start(dir, my_uid());
    let mut watcher = watch_empty(&lever);
    for (n, full, other) in [(1, &first, &second), (3, &second, &first), (5, &first, &second)] {
        hold_until_interrupted(full, other, &wal, n).write_all(EMPTY).unwrap();
    }
    let mut response = wait_for_attempt(&second, 7);
    std::thread::sleep(Duration::from_millis(700));
    fs::write(&wal, b"write").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    response.write_all(EMPTY).unwrap();
    drop(response);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(count_lines(&dir.join("exports.log")), 7);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"list"}))["threads"], json!([]));
    (lever, watcher, first, second)
}

#[test]
fn interrupted_unstamped_empty_exports_cannot_keep_rechecking_each_other() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, first, second) = watch_interrupted_rechecks(&dir.0, &db);
    let sessions = json!([unstamped("first"), unstamped("second")]);
    fs::remove_file(&first).unwrap();
    fs::remove_file(&second).unwrap();
    fs::write(&first, NONEMPTY).unwrap();
    fs::write(&second, EMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "first", None);
}

#[test]
fn an_idle_write_after_delayed_reconciliation_reveals_the_first_message_while_another_recheck_stalls() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let (_lever, mut watcher, first, second) = watch_interrupted_rechecks(&dir.0, &db);
    let mut delayed = hold_until_interrupted(&first, &second, &wal, 8);
    std::thread::sleep(Duration::from_millis(700));
    let listings = dir.0.join("listings");
    let before = count_lines(&listings);
    fs::write(&wal, b"finishing").unwrap();
    wait_until("the recheck's own write to be seen", || count_lines(&listings) > before);
    delayed.write_all(EMPTY).unwrap();
    drop(delayed);
    let _slow = wait_for_attempt(&second, 10);
    wait_for_interruption(&first, 11);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(count_lines(&dir.0.join("exports.log")), 11);
    fs::remove_file(&first).unwrap();
    fs::write(&first, NONEMPTY).unwrap();
    fs::write(&wal, b"first message").unwrap();
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "first", None);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 12);
}

#[test]
fn an_unstamped_empty_session_can_gain_its_first_message_while_another_export_stalls() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let empty = dir.0.join("export-ses_empty.json");
    fs::write(&empty, EMPTY).unwrap();
    let sessions = json!([session("old", 1), session("new", 2), unstamped("empty")]);
    write_sessions_file(&db, &sessions);
    expect_arrival(&mut watcher, "new", None);
    fs::write(&empty, NONEMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    expect_arrival(&mut watcher, "empty", None);
}

#[test]
fn first_write_as_a_listing_starts_during_an_older_export() {
    check_first_write_at_startup(ListingStartup::Writes, true);
}

#[test]
fn first_write_as_a_listing_starts_after_a_foreground_recheck() {
    check_first_write_at_startup(ListingStartup::WritesAfterRecheck, true);
}

#[test]
fn a_single_write_as_a_normally_quiet_listing_starts_reveals_the_first_message() {
    check_first_write_at_startup(ListingStartup::Quiet, true);
}

#[test]
fn a_database_replacement_after_a_previous_startup_write_reveals_the_first_message() {
    check_first_write_at_startup(ListingStartup::ReplacesDatabase, true);
}

#[test]
fn recreating_the_log_at_startup_is_still_one_write_for_a_quiet_session() {
    check_first_write_at_startup(ListingStartup::RecreatesLog, false);
}

#[test]
fn listing_startup_without_a_message_stops_while_an_older_export_stalls() {
    for startup in [
        ListingStartup::Writes,
        ListingStartup::WritesAfterRecheck,
        ListingStartup::Quiet,
    ] {
        check_first_write_at_startup(startup, false);
    }
}

enum ListingStartup {
    Writes,
    WritesAfterRecheck,
    ReplacesDatabase,
    RecreatesLog,
    Quiet,
}

fn check_first_write_at_startup(startup: ListingStartup, message: bool) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "empty");
    let rows = json!([session("old", 1), unstamped("empty")]);
    let (lever, mut watcher, _older) = if matches!(startup, ListingStartup::Quiet) {
        let data = dir.0.join("rows");
        let stub = opencode_writing_on_list(&dir.0, &data, &db, &dir.0.join("listings"));
        fs::write(&db, b"initial").unwrap();
        let started = watch_stalled_with(&dir.0, &data, stub);
        replace_with_fifo(&data);
        fs::write(&db, b"new session").unwrap();
        let mut first = wait_for_reader(&data);
        fs::remove_file(&data).unwrap();
        write_sessions_file(&data, &rows);
        fs::write(&wal, b"write during list").unwrap();
        serde_json::to_writer(&mut first, &rows).unwrap();
        started
    } else {
        let stub = scripted_opencode(&dir.0, &db, Some(&wal));
        let started = watch_stalled_with(&dir.0, &db, stub);
        write_sessions_file(&db, &rows);
        started
    };
    let recheck = matches!(startup, ListingStartup::WritesAfterRecheck);
    let recreate = matches!(startup, ListingStartup::RecreatesLog);
    let replace_database = matches!(startup, ListingStartup::ReplacesDatabase);
    let mut current = wait_for_attempt(&held, 2);
    if recheck {
        append_wal(&wal, b"write during export");
        current.write_all(EMPTY).unwrap();
        drop(current);
        current = wait_for_attempt(&held, 3);
    }
    let script = dir.0.join("script.json");
    let contents = fs::read(&script).unwrap();
    let contents = if replace_database {
        let mut script: Value = serde_json::from_slice(&contents).unwrap();
        script["touch_on_start"] = Value::Null;
        serde_json::to_vec(&script).unwrap()
    } else {
        contents
    };
    replace_with_fifo(&script);
    current.write_all(EMPTY).unwrap();
    drop(current);

    let mut startup = wait_for_reader(&script);
    fs::remove_file(&script).unwrap();
    fs::write(&script, &contents).unwrap();
    fs::remove_file(&held).unwrap();
    fs::write(&held, if message { NONEMPTY } else { EMPTY }).unwrap();
    let mut client = handshake(&lever.person);
    let listings = dir.0.join("listings");
    let before = count_lines(&listings);
    if recreate {
        fs::remove_file(&wal).unwrap();
    }
    if replace_database {
        write_sessions_file(&db, &rows);
    } else if message {
        append_wal(&wal, b"first message");
    }
    assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    startup.write_all(&contents).unwrap();
    drop(startup);
    if message {
        let id = expect_arrival(&mut watcher, "empty", None);
        let listed = ask_lever(&mut client, json!({"op":"list"}));
        assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
        assert_eq!(listed["threads"][0]["thread"], id);
    } else {
        wait_for_listing_pair(&listings, before);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
        assert_eq!(count_lines(&listings), before + 2);
    }
    assert_eq!(
        count_lines(&dir.0.join("exports.log")),
        2 + usize::from(recheck) + usize::from(message)
    );
}

#[test]
fn a_first_message_during_a_foreground_export_is_seen_before_a_stalled_export_ends() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "other");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let empty = dir.0.join("export-ses_empty.json");
    fs::write(&empty, EMPTY).unwrap();
    let sessions = json!([session("old", 1), unstamped("empty"), unstamped("other")]);
    write_sessions_file(&db, &sessions);
    let mut other = wait_for_reader(&held);
    fs::write(&empty, NONEMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    other.write_all(ARCHIVED).unwrap();
    drop(other);
    expect_arrival(&mut watcher, "empty", None);
}

#[test]
fn a_new_session_during_a_delayed_export_is_seen_while_that_export_is_still_stalled() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "empty");
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([unstamped("empty")]));
    let lever = opencode(&dir.0, &db)
        .env("STUB_TOUCH", dir.0.join("opencode.db-wal").to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    for attempt in 1..=5 {
        wait_for_attempt(&held, attempt).write_all(EMPTY).unwrap();
    }
    let before = Instant::now();
    std::thread::sleep(Duration::from_secs(2));
    let mut stalled = wait_for_attempt(&held, 6);
    assert!(before.elapsed() >= Duration::from_secs(4));
    let start = Instant::now();
    let mut client = handshake(&lever.person);
    write_sessions_file(&db, &json!([unstamped("empty"), session("new", 2)]));
    assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
    assert!(start.elapsed() < Duration::from_millis(500));
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        ask_lever(&mut client, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    fs::remove_file(&held).unwrap();
    fs::write(&held, EMPTY).unwrap();
    stalled.write_all(EMPTY).unwrap();
}

#[test]
fn a_new_session_during_the_last_foreground_recheck_appears_before_an_older_export_ends() {
    new_session_around_last_recheck(Some(EMPTY), true);
}

#[test]
fn a_new_session_in_the_delayed_listing_appears_even_if_an_empty_session_writes_during_export() {
    new_session_around_last_recheck(None, true);
}

#[test]
fn a_failed_foreground_recheck_cannot_hide_a_new_session() {
    new_session_around_last_recheck(Some(b"invalid"), true);
}

#[test]
fn one_write_during_a_quiet_foreground_recheck_still_reveals_a_new_session() {
    for reply in [EMPTY, b"invalid"] {
        new_session_around_last_recheck(Some(reply), false);
    }
}

fn new_session_around_last_recheck(export: Option<&[u8]>, writes_on_start: bool) {
    let during_listing = export.is_none();
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let data = if during_listing {
        dir.0.join("sessions")
    } else {
        db.clone()
    };
    let older = hold_export(&dir.0, "old");
    let empty = hold_export(&dir.0, "empty");
    let sessions = json!([session("old", 1), unstamped("empty")]);
    fs::write(&db, b"initial").unwrap();
    write_sessions_file(&data, &sessions);
    let wal = dir.0.join("opencode.db-wal");
    let mut stub = opencode(&dir.0, &data).env("OPENCODE_DB", db.to_str().unwrap());
    if writes_on_start {
        stub = stub.env("STUB_TOUCH", wal.to_str().unwrap());
    }
    let lever = stub.start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut older = wait_for_reader(&older);
    let mut client = handshake(&lever.person);
    let mut recheck = |attempt| {
        let output = wait_for_attempt(&empty, attempt);
        if !writes_on_start {
            fs::write(&wal, b"changed").unwrap();
            assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
        }
        output
    };
    for attempt in 2..=5 {
        recheck(attempt).write_all(EMPTY).unwrap();
    }
    let mut last = recheck(6);
    if during_listing {
        replace_with_fifo(&data);
        fs::remove_file(&empty).unwrap();
        fs::write(&empty, EMPTY).unwrap();
    }
    last.write_all(EMPTY).unwrap();
    drop(last);
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(2));
    let mut delayed = if during_listing {
        hold_listing_reply(&data, &sessions)
    } else {
        let reply = wait_for_attempt(&empty, 7);
        fs::remove_file(&empty).unwrap();
        fs::write(&empty, EMPTY).unwrap();
        reply
    };
    assert!(started.elapsed() >= Duration::from_secs(4));
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(
        &data,
        &json!([session("old", 1), unstamped("empty"), session("new", 2)]),
    );
    if during_listing {
        fs::write(&db, b"new session").unwrap();
    }
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    if let Some(bytes) = export {
        delayed.write_all(bytes).unwrap();
    }
    drop(delayed);

    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let id = expect_arrival(&mut watcher, "new", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["thread"], id);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
}

#[test]
fn a_store_write_after_a_foreground_recheck_can_reveal_the_first_message() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let older = hold_export(&dir.0, "old");
    let empty = hold_export(&dir.0, "empty");
    let sessions = json!([session("old", 1), unstamped("empty")]);
    write_sessions_file(&db, &sessions);
    let lever = opencode(&dir.0, &db)
        .env("STUB_TOUCH", dir.0.join("opencode.db-wal").to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let _older = wait_for_reader(&older);
    wait_for_attempt(&empty, 2).write_all(EMPTY).unwrap();
    let mut recheck = wait_for_attempt(&empty, 3);
    let listings = dir.0.join("listings");
    let before = count_lines(&listings);
    fs::remove_file(&empty).unwrap();
    fs::write(&empty, EMPTY).unwrap();
    recheck.write_all(EMPTY).unwrap();
    drop(recheck);
    wait_until("the listing after the recheck", || count_lines(&listings) > before);
    let exports = dir.0.join("exports.log");
    std::thread::sleep(Duration::from_millis(600));
    let settled = count_lines(&exports);
    assert!((3..=6).contains(&settled), "ran {settled} exports");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count_lines(&exports), settled);
    fs::write(&empty, NONEMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "empty", None);
}

#[test]
fn a_first_message_during_its_own_export_is_seen_before_a_stalled_export_ends() {
    first_message_during_export(StoreWrite::Database);
}

#[test]
fn a_first_message_during_the_recheck_is_seen_before_a_stalled_export_ends() {
    first_message_during_export(StoreWrite::DatabaseAfterStartup);
}

#[test]
fn a_first_message_in_the_wal_during_the_recheck_is_seen_before_a_stalled_export_ends() {
    first_message_during_export(StoreWrite::WalAfterStartup);
}

#[test]
fn a_first_message_during_a_recheck_survives_the_pass_budget_and_the_older_export_finishing() {
    first_message_across_passes(Stall::Finishes);
}

#[test]
fn a_first_message_in_the_wal_survives_the_pass_budget_while_the_older_export_stalls() {
    first_message_across_passes(Stall::Continues);
}

#[test]
fn a_foreground_recheck_survives_the_pass_budget_and_a_new_background_export() {
    first_message_across_passes(Stall::Replaced);
}

enum Stall {
    Finishes,
    Continues,
    Replaced,
}

fn first_message_across_passes(stall: Stall) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "growing");
    let (_lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    write_sessions_file(&db, &json!([session("old", 1), unstamped("growing")]));
    let mut first = wait_for_reader(&held);
    let sessions = json!([session("old", 1), unstamped("growing"), unstamped("tail")]);
    let tail = if matches!(stall, Stall::Replaced) {
        Some(hold_export(&dir.0, "tail"))
    } else {
        fs::write(dir.0.join("export-ses_tail.json"), EMPTY).unwrap();
        None
    };
    write_sessions_file(&db, &sessions);
    first.write_all(EMPTY).unwrap();
    drop(first);
    let mut recheck = wait_for_attempt(&held, 3);
    fs::remove_file(&held).unwrap();
    if !matches!(stall, Stall::Continues) {
        older.write_all(EMPTY).unwrap();
        drop(older);
    }
    match stall {
        Stall::Finishes => {
            fs::write(&held, NONEMPTY).unwrap();
            write_sessions_file(&db, &sessions);
        }
        Stall::Continues => {
            fs::write(&held, NONEMPTY).unwrap();
            fs::write(dir.0.join("opencode.db-wal"), b"first message").unwrap();
        }
        Stall::Replaced => fs::write(&held, EMPTY).unwrap(),
    }
    std::thread::sleep(Duration::from_millis(1650));
    recheck.write_all(EMPTY).unwrap();
    drop(recheck);
    let _slow = tail.map(|fifo| {
        let pending = wait_for_reader(&fifo);
        std::thread::sleep(Duration::from_millis(750));
        fs::write(&held, NONEMPTY).unwrap();
        write_sessions_file(&db, &sessions);
        pending
    });
    expect_arrival(&mut watcher, "growing", None);
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_growing\nses_growing\nses_tail\nses_growing\n"
    );
}

#[test]
fn a_first_message_is_seen_when_a_recheck_takes_the_background_slot() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "growing");
    let (_lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let sessions = json!([session("old", 1), unstamped("growing")]);
    write_sessions_file(&db, &sessions);
    let mut first = wait_for_reader(&held);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    write_sessions_file(&db, &sessions);
    first.write_all(EMPTY).unwrap();
    drop(first);
    let mut stale = wait_for_attempt(&held, 3);
    expect_arrival(&mut watcher, "old", None);
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    fs::write(dir.0.join("opencode.db-wal"), b"first message").unwrap();
    stale.write_all(EMPTY).unwrap();
    drop(stale);
    expect_arrival(&mut watcher, "growing", None);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 4);
}

#[test]
fn a_first_message_after_a_background_recheck_is_seen_while_the_next_export_stalls() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let growing = hold_export(&dir.0, "growing");
    let next = hold_export(&dir.0, "next");
    write_sessions_file(&db, &json!([unstamped("growing")]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut first = wait_for_reader(&growing);
    std::thread::sleep(Duration::from_millis(650));
    fs::write(&wal, b"startup").unwrap();
    first.write_all(EMPTY).unwrap();
    drop(first);
    let mut recheck = wait_for_attempt(&growing, 2);
    std::thread::sleep(Duration::from_millis(650));
    write_sessions_file(&db, &json!([unstamped("growing"), session("next", 2)]));
    let mut short = wait_for_attempt(&next, 3);
    wait_until("the short attempt to end", || {
        short
            .write_all(b" ")
            .is_err_and(|err| err.kind() == std::io::ErrorKind::BrokenPipe)
    });
    fs::remove_file(&growing).unwrap();
    fs::write(&growing, EMPTY).unwrap();
    recheck.write_all(EMPTY).unwrap();
    drop(recheck);
    let _slow = wait_for_attempt(&next, 4);
    std::thread::sleep(Duration::from_millis(800));
    fs::write(&growing, NONEMPTY).unwrap();
    fs::write(&wal, b"first message").unwrap();
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "growing", None);
}

#[test]
fn an_idle_write_during_another_background_recheck_reveals_the_first_message() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let old = dir.0.join("export-ses_old.json");
    let growing = dir.0.join("export-ses_growing.json");
    let sessions = json!([unstamped("old"), unstamped("growing")]);
    fs::write(&old, EMPTY).unwrap();
    fs::write(&growing, EMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let exports = dir.0.join("exports.log");
    wait_until("both empty exports", || count_lines(&exports) == 2);
    fs::remove_file(&old).unwrap();
    let held = hold_export(&dir.0, "old");
    write_sessions_file(&db, &sessions);
    let _older = wait_for_reader(&held);
    wait_until("both rechecks", || count_lines(&exports) == 4);
    std::thread::sleep(Duration::from_millis(350));
    fs::write(&growing, NONEMPTY).unwrap();
    fs::write(dir.0.join("opencode.db-wal"), b"first message").unwrap();
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "growing", None);
}

#[test]
fn a_first_message_while_the_next_listing_is_in_flight_invalidates_a_foreground_recheck() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let old = hold_export(&dir.0, "old");
    let growing = hold_export(&dir.0, "growing");
    fs::write(&db, b"data").unwrap();
    write_sessions_file(&data, &json!([session("old", 1)]));
    let lever = opencode(&dir.0, &data)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut older = wait_for_reader(&old);
    let rows = json!([session("old", 1), unstamped("growing")]);
    write_sessions_file(&data, &rows);
    fs::write(&wal, b"new session").unwrap();
    let mut first = wait_for_reader(&growing);
    fs::write(&wal, b"startup").unwrap();
    first.write_all(EMPTY).unwrap();
    drop(first);
    let mut recheck = wait_for_attempt(&growing, 3);
    replace_with_fifo(&data);
    older.write_all(EMPTY).unwrap();
    drop(older);
    recheck.write_all(EMPTY).unwrap();
    drop(recheck);
    let mut listing = wait_for_reader(&data);
    fs::remove_file(&growing).unwrap();
    fs::write(&growing, NONEMPTY).unwrap();
    write_sessions_file(&data, &rows);
    fs::write(&wal, b"first message").unwrap();
    serde_json::to_writer(&mut listing, &rows).unwrap();
    drop(listing);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "growing", None);
}

#[test]
fn a_first_message_during_repeated_budget_rollovers_is_seen_without_another_write() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let growing = hold_export(&dir.0, "growing");
    let other = hold_export(&dir.0, "other");
    let (_lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let mut sessions = json!([session("old", 1), unstamped("growing"), unstamped("other")]);
    write_sessions_file(&db, &sessions);
    wait_for_attempt(&growing, 2).write_all(EMPTY).unwrap();
    let mut initial = wait_for_attempt(&other, 3);
    sessions.as_array_mut().unwrap().push(unstamped("tail"));
    let tail = hold_export(&dir.0, "tail");
    write_sessions_file(&db, &sessions);
    initial.write_all(EMPTY).unwrap();
    drop(initial);
    wait_for_attempt(&growing, 4).write_all(EMPTY).unwrap();
    let mut recheck = wait_for_attempt(&other, 5);
    write_sessions_file(&db, &sessions);
    recheck.write_all(EMPTY).unwrap();
    drop(recheck);
    exhaust_pass(&tail, 6);
    let mut stale = wait_for_attempt(&growing, 7);
    fs::remove_file(&growing).unwrap();
    fs::write(&growing, NONEMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    older.write_all(EMPTY).unwrap();
    drop(older);
    stale.write_all(EMPTY).unwrap();
    drop(stale);
    exhaust_pass(&other, 8);
    expect_arrival(&mut watcher, "growing", None);
}

fn exhaust_pass(fifo: &Path, attempt: usize) {
    let held = wait_for_attempt(fifo, attempt);
    fs::remove_file(fifo).unwrap();
    fs::write(fifo, EMPTY).unwrap();
    wait_for_export_end(held);
}

fn first_message_during_export(write: StoreWrite) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "empty");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let sessions = json!([session("old", 1), unstamped("empty")]);
    write_sessions_file(&db, &sessions);
    let mut stale = wait_for_reader(&held);
    let wal = dir.0.join("opencode.db-wal");
    if !matches!(write, StoreWrite::Database) {
        fs::write(&wal, b"startup").unwrap();
        stale.write_all(EMPTY).unwrap();
        drop(stale);
        stale = wait_for_attempt(&held, 3);
    }
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    match write {
        StoreWrite::Database | StoreWrite::DatabaseAfterStartup => write_sessions_file(&db, &sessions),
        StoreWrite::WalAfterStartup => fs::write(&wal, b"first message").unwrap(),
    }
    std::thread::sleep(Duration::from_millis(180));
    stale.write_all(EMPTY).unwrap();
    drop(stale);
    expect_arrival(&mut watcher, "empty", None);
}

fn wait_for_listing_pair(listings: &Path, before: usize) {
    wait_until("both listing requests while the export is open", || {
        count_lines(listings) >= before + 2
    });
}

fn write_while_exporting(dir: &Path, contents: &[u8]) {
    let listings = dir.join("listings");
    let before = count_lines(&listings);
    fs::write(dir.join("store/opencode.db-wal"), contents).unwrap();
    wait_for_listing_pair(&listings, before);
}

fn before_last_background_recheck(dir: &Path, export_writes: bool) -> (RunningLever, UnixStream, PathBuf) {
    let store = dir.join("store");
    fs::create_dir(&store).unwrap();
    let db = store.join("opencode.db");
    let held = hold_export(dir, "slow");
    let exports = dir.join("exports.log");
    write_sessions_file(&db, &json!([unstamped("slow")]));
    let wal = store.join("opencode.db-wal");
    let mut stub = scripted_opencode(dir, &db, Some(&wal));
    if export_writes {
        stub = stub.env("STUB_TOUCH", wal.to_str().unwrap());
    }
    let lever = stub.start(dir, my_uid());
    let mut watcher = watch_empty(&lever);
    let listings = dir.join("listings");
    for n in 1..=2 {
        let mut output = wait_for_attempt(&held, n);
        let before = count_lines(&listings);
        std::thread::sleep(Duration::from_millis(700));
        wait_for_listing_pair(&listings, before);
        std::thread::sleep(Duration::from_millis(50));
        write_while_exporting(dir, b"write");
        output.write_all(EMPTY).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(count_lines(&exports), 2);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"list"}))["threads"], json!([]));
    (lever, watcher, held)
}

fn write_during_last_background_recheck(
    dir: &Path,
    next: Option<&[u8]>,
    export_writes: bool,
) -> (RunningLever, UnixStream, PathBuf) {
    let (lever, watcher, held) = before_last_background_recheck(dir, export_writes);
    let mut stale = wait_for_attempt(&held, 3);
    std::thread::sleep(Duration::from_millis(1000));
    if let Some(next) = next {
        fs::remove_file(&held).unwrap();
        fs::write(&held, next).unwrap();
    }
    write_while_exporting(dir, b"first message");
    stale.write_all(EMPTY).unwrap();
    drop(stale);
    (lever, watcher, held)
}

#[test]
fn a_first_message_during_the_listing_that_collects_a_quiet_recheck_is_seen() {
    let dir = TempDir::new();
    let (lever, mut watcher, held) = before_last_background_recheck(&dir.0, false);
    let script = dir.0.join("script.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&script).unwrap()).unwrap();
    settings["touch_on_start"] = Value::Null;
    let quiet = serde_json::to_vec(&settings).unwrap();
    fs::write(&script, &quiet).unwrap();
    let mut third = wait_for_attempt(&held, 3);
    std::thread::sleep(Duration::from_millis(1000));
    replace_with_fifo(&script);
    third.write_all(EMPTY).unwrap();
    drop(third);

    let mut listing = wait_for_reader(&script);
    fs::remove_file(&script).unwrap();
    fs::write(&script, &quiet).unwrap();
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    let mut client = handshake(&lever.person);
    let wal = dir.0.join("store/opencode.db-wal");
    append_wal(&wal, b"first message");
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    append_wal(&wal, b"commit");
    listing.write_all(&quiet).unwrap();
    drop(listing);

    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let id = expect_arrival(&mut watcher, "slow", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["thread"], id);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 4);
}

#[test]
fn an_unstamped_session_can_gain_its_first_message_during_its_last_background_recheck() {
    let dir = TempDir::new();
    let (_lever, mut watcher, _) = write_during_last_background_recheck(&dir.0, Some(NONEMPTY), false);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "slow", None);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(count_lines(&dir.0.join("exports.log")), 4);
}

#[test]
fn a_listing_startup_write_cannot_restart_a_timed_out_foreground_recheck() {
    check_last_foreground_recheck(false, None);
}

#[test]
fn export_startup_writes_cannot_restore_the_full_deadline_after_reconciliation() {
    check_last_foreground_recheck(true, None);
}

#[test]
fn an_empty_optional_recheck_cannot_trigger_another_export_with_its_own_write() {
    check_last_foreground_recheck(true, Some(EMPTY));
}

#[test]
fn a_failed_optional_recheck_cannot_delay_the_next_store_write() {
    check_last_foreground_recheck(true, Some(b"{"));
}

#[test]
fn a_write_before_listing_startup_is_not_lost_with_the_listings_own_write() {
    check_write_before_listing_startup(StartupWrite::Separate);
}

#[test]
fn a_database_edit_and_a_startup_write_in_one_watcher_drain_recheck_a_quiet_session() {
    check_write_before_listing_startup(StartupWrite::QueuedDatabase);
}

#[test]
fn two_wal_appends_in_one_watcher_drain_recheck_a_quiet_session() {
    check_write_before_listing_startup(StartupWrite::QueuedWal);
}

enum StartupWrite {
    Separate,
    QueuedDatabase,
    QueuedWal,
}

fn pause_before_watcher_drain(lever: &RunningLever) {
    lever.signal(libc::SIGSTOP);
    wait_until("Lever to stop before reading the store watcher", || {
        fs::read_to_string(format!("/proc/{}/status", lever.pid()))
            .unwrap()
            .contains("State:\tT")
    });
}

fn append_wal(wal: &Path, bytes: &[u8]) {
    fs::OpenOptions::new()
        .append(true)
        .open(wal)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn check_write_before_listing_startup(write: StartupWrite) {
    let dir = TempDir::new();
    let (lever, mut watcher, held) = write_during_last_background_recheck(&dir.0, None, true);
    let mut fourth = wait_for_attempt(&held, 4);
    let script = dir.0.join("script.json");
    let contents = fs::read(&script).unwrap();
    replace_with_fifo(&script);
    fourth.write_all(b"{").unwrap();
    drop(fourth);

    let mut startup = wait_for_reader(&script);
    fs::remove_file(&script).unwrap();
    fs::write(&script, &contents).unwrap();
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    let mut client = handshake(&lever.person);
    let wal = dir.0.join("store/opencode.db-wal");
    let one_drain = !matches!(write, StartupWrite::Separate);
    if one_drain {
        pause_before_watcher_drain(&lever);
    }
    if matches!(write, StartupWrite::QueuedDatabase) {
        write_sessions_file(&dir.0.join("store/opencode.db"), &json!([unstamped("slow")]));
    } else {
        append_wal(&wal, b"first message");
    }
    if !one_drain {
        assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
        assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    }
    let before = fs::metadata(&wal).unwrap().len();
    startup.write_all(&contents).unwrap();
    drop(startup);
    if one_drain {
        wait_until("the listing to write at startup", || {
            fs::metadata(&wal).unwrap().len() > before
        });
        lever.signal(libc::SIGCONT);
    }

    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let thread = expect_arrival(&mut watcher, "slow", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["threads"][0]["thread"], thread);
    assert_eq!(count_lines(&dir.0.join("exports.log")), 5);
}

fn check_last_foreground_recheck(export_writes: bool, response: Option<&[u8]>) {
    let dir = TempDir::new();
    let (_lever, mut watcher, held) = write_during_last_background_recheck(&dir.0, None, export_writes);
    if let Some(response) = response {
        wait_for_attempt(&held, 4).write_all(response).unwrap();
    } else {
        wait_for_interruption(&held, 4);
    }
    std::thread::sleep(Duration::from_millis(800));
    let exports = dir.0.join("exports.log");
    assert_eq!(count_lines(&exports), 4);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"list"}))["threads"], json!([]));
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    fs::write(dir.0.join("store/opencode.db-wal"), b"later write").unwrap();
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "slow", None);
    assert_eq!(count_lines(&exports), 5);
}

#[test]
fn a_shortened_export_is_retried_with_its_full_deadline_without_a_new_stamp() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, mut older, second) = watch_two_stalls(&dir.0, &db);
    let released = Instant::now();
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    let mut retry = wait_for_reader(&second);
    assert!(
        released.elapsed() < Duration::from_secs(3),
        "the retry took {:?}",
        released.elapsed()
    );
    expect_arrival(&mut watcher, "old", None);
    std::thread::sleep(Duration::from_millis(2100));
    retry.write_all(NONEMPTY).unwrap();
    drop(retry);
    expect_arrival(&mut watcher, "second", None);
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_second\nses_new\nses_second\n"
    );
}

#[test]
fn a_store_write_invalidates_a_delayed_export_without_an_update_stamp() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "old");
    let old = unstamped("old");
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([old]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut older = wait_for_reader(&held);
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(&db, &json!([old, session("new", 2)]));
    expect_arrival(&mut watcher, "new", None);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    wait_until("the listing after the export", || {
        count_lines(&dir.0.join("listings")) >= 6
    });
    write_sessions_file(&db, &json!([old, session("new", 3)]));
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn an_archive_early_in_an_unstamped_confirmation_invalidates_the_whole_export() {
    archive_during_confirmation(StoreWrite::Database);
    archive_during_confirmation(StoreWrite::DatabaseAfterStartup);
}

#[test]
fn a_second_wal_write_during_confirmation_invalidates_an_unstamped_export() {
    archive_during_confirmation(StoreWrite::WalAfterStartup);
}

#[test]
fn two_wal_appends_in_one_watcher_drain_invalidate_a_foreground_export() {
    archive_in_one_drain(false);
}

#[test]
fn two_wal_appends_in_one_watcher_drain_invalidate_a_delayed_confirmation() {
    archive_in_one_drain(true);
}

fn archive_in_one_drain(delayed: bool) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "edited");
    let exports = dir.0.join("exports.log");
    fs::write(&wal, b"initial").unwrap();
    write_sessions_file(&db, &json!([unstamped("edited")]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut client = handshake(&lever.person);
    let confirming = if delayed { 2 } else { 3 };
    for attempt in 1..=confirming {
        let mut reply = wait_for_attempt(&held, attempt);
        if attempt == confirming {
            fs::remove_file(&held).unwrap();
            fs::write(&held, ARCHIVED).unwrap();
            pause_before_watcher_drain(&lever);
        }
        append_wal(&wal, b"startup");
        if attempt == confirming {
            append_wal(&wal, b"archive");
            lever.signal(libc::SIGCONT);
        }
        assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
        if delayed {
            std::thread::sleep(Duration::from_millis(650));
        }
        reply.write_all(NONEMPTY).unwrap();
    }
    expect_archive_recheck(&mut watcher, &exports, confirming);
}

fn expect_archive_recheck(watcher: &mut UnixStream, exports: &Path, confirming: usize) {
    let deadline = Instant::now() + Duration::from_secs(9);
    loop {
        let retried = count_lines(exports) > confirming;
        write_frame(watcher, &json!({"op":"list"})).unwrap();
        let listed = read_frame(watcher).unwrap();
        assert_eq!(listed["reply"], "list", "{listed}");
        assert_eq!(listed["threads"], json!([]));
        if retried {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "waiting for a fresh export after the archive"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn an_archive_beside_a_listing_startup_write_invalidates_a_confirmation() {
    for delayed in [false, true] {
        check_confirmation_startup(delayed, true, true);
    }
}

#[test]
fn a_repeated_listing_startup_write_alone_keeps_a_foreground_confirmation() {
    check_confirmation_startup(false, true, false);
}

#[test]
fn a_first_write_at_listing_startup_can_archive_an_unstamped_session() {
    for delayed in [false, true] {
        check_confirmation_startup(delayed, false, true);
    }
}

fn check_confirmation_startup(delayed: bool, writes_on_start: bool, archive: bool) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "edited");
    let exports = dir.0.join("exports.log");
    fs::write(&wal, b"initial").unwrap();
    let stub = scripted_opencode(&dir.0, &db, writes_on_start.then_some(wal.as_path()))
        .env("STUB_TOUCH", wal.to_str().unwrap());
    let (_lever, mut watcher, _older, confirming) = if delayed {
        write_sessions_file(&db, &json!([unstamped("edited")]));
        let lever = stub.start(&dir.0, my_uid());
        let watcher = watch_empty(&lever);
        let mut first = wait_for_reader(&held);
        std::thread::sleep(Duration::from_millis(700));
        first.write_all(NONEMPTY).unwrap();
        (lever, watcher, None, 2)
    } else {
        let (lever, watcher, older) = watch_stalled_with(&dir.0, &db, stub);
        write_sessions_file(&db, &json!([session("old", 1), unstamped("edited")]));
        for n in 2..=3 {
            wait_for_attempt(&held, n).write_all(NONEMPTY).unwrap();
        }
        (lever, watcher, Some(older), 4)
    };
    let mut stale = wait_for_attempt(&held, confirming);
    if delayed {
        std::thread::sleep(Duration::from_millis(650));
    }
    let script = dir.0.join("script.json");
    let contents = fs::read(&script).unwrap();
    replace_with_fifo(&script);
    stale.write_all(NONEMPTY).unwrap();
    drop(stale);
    let mut startup = wait_for_reader(&script);
    fs::remove_file(&script).unwrap();
    fs::write(&script, &contents).unwrap();
    fs::remove_file(&held).unwrap();
    if archive {
        fs::write(&held, ARCHIVED).unwrap();
        append_wal(&wal, b"archive");
    } else {
        fs::write(&held, NONEMPTY).unwrap();
    }
    startup.write_all(&contents).unwrap();
    drop(startup);
    if archive {
        expect_archive_recheck(&mut watcher, &exports, confirming);
    } else {
        expect_arrival(&mut watcher, "edited", None);
        assert_eq!(count_lines(&exports), confirming);
    }
}

#[test]
fn an_archive_in_the_wal_while_a_listing_answers_invalidates_the_confirmation() {
    archive_in_the_wal_during_listing(false, false);
    archive_in_the_wal_during_listing(true, false);
}

#[test]
fn an_extra_write_when_both_listing_requests_write_invalidates_a_delayed_confirmation() {
    archive_in_the_wal_during_listing(false, true);
    archive_in_the_wal_during_listing(true, true);
}

fn archive_in_the_wal_during_listing(second: bool, requests_write: bool) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let data = dir.0.join("sessions");
    let held = hold_export(&dir.0, "old");
    let snapshot = json!([unstamped("old")]);
    fs::write(&db, b"data").unwrap();
    write_sessions_file(&data, &snapshot);
    let stub = if requests_write {
        opencode_writing_on_list(&dir.0, &data, &db, &wal)
    } else {
        scripted_opencode(&dir.0, &data, Some(&wal)).env("OPENCODE_DB", db.to_str().unwrap())
    };
    let lever = stub.env("STUB_TOUCH", wal.to_str().unwrap()).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut first = wait_for_reader(&held);
    std::thread::sleep(Duration::from_millis(800));
    first.write_all(NONEMPTY).unwrap();
    drop(first);
    let mut stale = wait_for_attempt(&held, 2);
    replace_with_fifo(&data);
    if requests_write {
        std::thread::sleep(Duration::from_millis(650));
    }
    let mut listing = wait_for_reader(&data);
    if second {
        replace_with_fifo(&data);
        serde_json::to_writer(&mut listing, &snapshot).unwrap();
        drop(listing);
        listing = wait_for_reader(&data);
    }
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(&data, &snapshot);
    if requests_write {
        append_wal(&wal, b"archive");
    } else {
        fs::write(&wal, b"archive").unwrap();
    }
    stale.write_all(NONEMPTY).unwrap();
    drop(stale);
    serde_json::to_writer(&mut listing, &snapshot).unwrap();
    drop(listing);
    wait_until("a fresh export after the archive", || {
        count_lines(&dir.0.join("exports.log")) >= 3
    });
    assert_eq!(ask_lever(&mut watcher, json!({"op":"list"}))["threads"], json!([]));
}

enum StoreWrite {
    Database,
    DatabaseAfterStartup,
    WalAfterStartup,
}

fn archive_during_confirmation(archive: StoreWrite) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "old");
    let exports = dir.0.join("exports.log");
    let old = unstamped("old");
    write_sessions_file(&db, &json!([old]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut first = wait_for_reader(&held);
    if !matches!(archive, StoreWrite::Database) {
        fs::write(&wal, b"startup").unwrap();
    }
    std::thread::sleep(Duration::from_millis(650));
    first.write_all(NONEMPTY).unwrap();
    drop(first);
    let mut stale = wait_for_attempt(&held, 2);
    if matches!(archive, StoreWrite::WalAfterStartup) {
        fs::write(&wal, b"startup").unwrap();
    }
    std::thread::sleep(Duration::from_millis(100));
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    match archive {
        StoreWrite::Database | StoreWrite::DatabaseAfterStartup => write_sessions_file(&db, &json!([old])),
        StoreWrite::WalAfterStartup => fs::write(&wal, b"archive").unwrap(),
    }
    std::thread::sleep(Duration::from_millis(600));
    stale.write_all(NONEMPTY).unwrap();
    drop(stale);
    wait_until("a fresh export after the archive", || count_lines(&exports) >= 3);
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([old, session("new", 2)]));
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn listing_and_export_startup_writes_do_not_hide_an_unstamped_session() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let held = hold_export(&dir.0, "slow");
    let exports = dir.0.join("exports.log");
    write_sessions_file(&db, &json!([unstamped("slow")]));
    let lever = scripted_opencode(&dir.0, &db, Some(&wal))
        .env("STUB_TOUCH", wal.to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    for n in 1..=2 {
        let mut output = wait_for_attempt(&held, n);
        std::thread::sleep(Duration::from_millis(800));
        output.write_all(NONEMPTY).unwrap();
    }
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "slow", None);
    assert_eq!(count_lines(&exports), 2);
}

#[test]
fn repeated_writes_during_confirmation_leave_a_positive_export_eligible_for_retry() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "slow");
    let exports = dir.0.join("exports.log");
    write_sessions_file(&db, &json!([unstamped("slow")]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    for n in 1..=4 {
        let mut output = wait_for_attempt(&held, n);
        std::thread::sleep(Duration::from_millis(700));
        if n % 2 == 0 {
            fs::write(dir.0.join("opencode.db-wal"), b"write").unwrap();
            std::thread::sleep(Duration::from_millis(150));
        }
        if n == 4 {
            fs::remove_file(&held).unwrap();
            fs::write(&held, NONEMPTY).unwrap();
        }
        output.write_all(NONEMPTY).unwrap();
    }
    let released = Instant::now();
    watcher.set_read_timeout(Some(Duration::from_secs(9))).unwrap();
    expect_arrival(&mut watcher, "slow", None);
    assert!(released.elapsed() >= Duration::from_secs(5));
    assert_eq!(count_lines(&exports), 5);
}

#[test]
fn repeated_writes_during_foreground_checks_settle_until_an_independent_write() {
    check_inconclusive_exports(false, false);
}

#[test]
fn repeated_writes_during_delayed_checks_settle_until_an_independent_write() {
    check_inconclusive_exports(true, false);
}

#[test]
fn the_last_retry_can_confirm_a_session_when_the_extra_writes_stop() {
    check_inconclusive_exports(false, true);
}

fn check_inconclusive_exports(delayed: bool, stop_writing: bool) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let wal = dir.0.join("opencode.db-wal");
    let exports = dir.0.join("exports.log");
    let held = hold_export(&dir.0, "busy");
    let rows = json!([unstamped("busy")]);
    write_sessions_file(&db, &rows);
    let lever = scripted_opencode(&dir.0, &db, Some(&wal))
        .env("STUB_TOUCH", wal.to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut client = handshake(&lever.person);
    let mut last = Instant::now();
    let attempts = if delayed { 8 } else { 9 };
    for n in 1..=attempts {
        let delay = match (delayed, n) {
            (false, 4) | (true, 5) => Duration::from_secs(5),
            (_, 7) => Duration::from_secs(10),
            _ => Duration::ZERO,
        };
        if stop_writing && n == 7 {
            fs::remove_file(&held).unwrap();
            fs::write(&held, NONEMPTY).unwrap();
            watcher.set_read_timeout(Some(delay + Duration::from_secs(4))).unwrap();
            expect_arrival(&mut watcher, "busy", None);
            assert!(last.elapsed() >= delay);
            assert_eq!(count_lines(&exports), attempts);
            return;
        }
        while count_lines(&exports) < n {
            assert!(
                last.elapsed() < delay + Duration::from_secs(4),
                "waiting for export {n}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(last.elapsed() >= delay, "export {n} after {:?}", last.elapsed());
        let mut response = wait_for_reader(&held);
        let mut log = fs::OpenOptions::new().append(true).open(&wal).unwrap();
        assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
        log.write_all(b"startup\n").unwrap();
        assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
        std::thread::sleep(Duration::from_millis(if delayed { 700 } else { 30 }));
        log.write_all(b"mid-export\n").unwrap();
        assert_eq!(ask_lever(&mut client, json!({"op":"status"}))["reply"], "status");
        last = Instant::now();
        response.write_all(NONEMPTY).unwrap();
    }
    std::thread::sleep(Duration::from_millis(800));
    let listings = dir.0.join("listings");
    let before = count_lines(&listings);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(count_lines(&listings), before);
    assert_eq!(count_lines(&exports), attempts);
    assert_eq!(ask_lever(&mut client, json!({"op":"list"}))["threads"], json!([]));
    fs::remove_file(&held).unwrap();
    fs::write(&held, NONEMPTY).unwrap();
    write_sessions_file(&db, &rows);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let thread = expect_arrival(&mut watcher, "busy", None);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["thread"], thread);
}

#[test]
fn two_slow_unstamped_sessions_can_each_confirm_their_messages_despite_export_writes() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let first = hold_export(&dir.0, "first");
    let second = hold_export(&dir.0, "second");
    let sessions = json!([unstamped("first"), unstamped("second")]);
    write_sessions_file(&db, &sessions);
    let lever = opencode(&dir.0, &db)
        .env("STUB_TOUCH", dir.0.join("opencode.db-wal").to_str().unwrap())
        .start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let exports = dir.0.join("exports.log");
    let mut older = wait_for_reader(&first);
    wait_until("the second export", || count_lines(&exports) >= 2);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    wait_until("a full attempt to confirm the first export", || {
        count_lines(&exports) >= 3
    });
    assert_eq!(
        fs::read_to_string(&exports).unwrap(),
        "ses_first\nses_second\nses_first\n"
    );
    watcher.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    for (n, held) in [(3, &first), (4, &second), (5, &second)] {
        let mut output = wait_for_attempt(held, n);
        std::thread::sleep(Duration::from_millis(800));
        output.write_all(NONEMPTY).unwrap();
    }
    let first_id = expect_arrival(&mut watcher, "first", None);
    expect_arrival(&mut watcher, "second", Some(&first_id));
    assert_eq!(count_lines(&exports), 5);
}

#[test]
fn observing_a_removal_invalidates_the_export_even_if_the_same_stamp_returns() {
    check_restored_stamp(None);
}

#[test]
fn losing_or_changing_the_stamp_invalidates_a_delayed_result_even_if_the_same_stamp_returns() {
    for interim in [unstamped("old"), session("old", 2)] {
        check_restored_stamp(Some(interim));
    }
}

fn check_restored_stamp(interim: Option<Value>) {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    let mut snapshot = vec![session("new", 2)];
    snapshot.extend(interim);
    write_sessions_file(&db, &json!(snapshot));
    expect_arrival(&mut watcher, "new", None);
    let held = dir.0.join("export-ses_old.json");
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    write_sessions_file(&db, &json!([session("old", 1), session("new", 3)]));
    expect_arrival(&mut watcher, "new", None);
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    wait_until("a fresh export after the stamp returns", || {
        count_lines(&dir.0.join("exports.log")) >= 3
    });
    write_sessions_file(&db, &json!([session("old", 1), session("new", 4)]));
    expect_arrival(&mut watcher, "new", None);
    let mut client = handshake(&lever.person);
    let listed = ask_lever(&mut client, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["threads"][0]["title"], "new");
}

#[test]
fn a_live_listing_drops_a_completed_export_even_when_no_unseen_sessions_remain() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "old");
    fs::write(dir.0.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(&db, &json!([]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "Keep working");
    read_until(&mut peer, |f| f["event"] == "text");
    let mut watcher = handshake(&lever.surface);
    let initial = ask_lever(&mut watcher, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"][0]["thread"], thread);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    write_sessions_file(&db, &json!([session("old", 1)]));
    let mut older = wait_for_reader(&held);
    write_sessions_file(&db, &json!([session("new", 2)]));
    expect_arrival(&mut watcher, "new", Some(&thread));
    let listings = dir.0.join("listings");
    let before = count_lines(&listings);
    fs::remove_file(&held).unwrap();
    fs::write(&held, ARCHIVED).unwrap();
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    wait_until("the listing without the old session", || {
        count_lines(&listings) > before
    });
    write_sessions_file(&db, &json!([session("old", 1), session("new", 3)]));
    expect_arrival(&mut watcher, "new", Some(&thread));
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_old\nses_new\nses_old\n"
    );
}
