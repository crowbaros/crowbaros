use super::{count_lines, write_sessions_file};
use crate::common::*;
use rustix::fs::{CWD, Mode, OFlags, mkfifoat, open};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const NONEMPTY: &[u8] = br#"{"info":{},"messages":[{}]}"#;
const ARCHIVED: &[u8] = br#"{"info":{"time":{"archived":4000}},"messages":[{}]}"#;

fn opencode(dir: &Path, db: &Path) -> Stub {
    let script = write_script(
        dir,
        &json!({
            "list_sessions": true, "sessions_file": db, "touch_on_list": dir.join("listings"),
            "session_id": "ses_owned",
            "turns": [{"steps":[{"kind":"text","text":"Working"}],"stall":true}]
        }),
    );
    Stub::opencode(&script)
        .env("OPENCODE_DB", db.to_str().unwrap())
        .env("STUB_EXPORT_DIR", dir.to_str().unwrap())
        .lever_args(&["--discovery-debounce-ms", "40"])
}

fn session(name: &str, minute: u8) -> Value {
    json!({
        "session_id": format!("ses_{name}"), "cwd": "/tmp", "title": name,
        "updated_at": format!("2026-04-10T10:{minute:02}:00Z")
    })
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

fn watch_empty(lever: &RunningLever) -> UnixStream {
    let mut watcher = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list","watch":true}))["threads"],
        json!([])
    );
    watcher
}

fn watch_stalled_session(dir: &Path, db: &Path) -> (RunningLever, UnixStream, File) {
    let held = hold_export(dir, "old");
    fs::write(dir.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(db, &json!([session("old", 1)]));
    let lever = opencode(dir, db).start(dir, my_uid());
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
fn a_live_list_excludes_non_threads_and_retries_a_failed_export_without_blocking_stop() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "old");
    for (name, export) in [
        ("new", NONEMPTY),
        ("child", br#"{"info":{"parentID":"ses_new"},"messages":[{}]}"#),
        ("empty", br#"{"info":{},"messages":[]}"#),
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
    let sessions = json!([
        {"session_id":"ses_first", "cwd":"/tmp", "title":"first"},
        {"session_id":"ses_second", "cwd":"/tmp", "title":"second"}
    ]);
    write_sessions_file(&db, &sessions);
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    let mut a = wait_for_reader(&first);
    let mut b = wait_for_reader(&second);
    let empty = br#"{"info":{},"messages":[]}"#;
    std::thread::sleep(Duration::from_millis(300));
    a.write_all(empty).unwrap();
    drop(a);
    std::thread::sleep(Duration::from_millis(500));
    b.write_all(empty).unwrap();
    drop(b);
    std::thread::sleep(Duration::from_millis(1100));
    let listings = dir.0.join("listings");
    let settled = count_lines(&listings);
    assert!((2..=4).contains(&settled), "listed {settled} times");
    assert_eq!(
        fs::read_to_string(dir.0.join("exports.log")).unwrap(),
        "ses_first\nses_second\n"
    );
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(count_lines(&listings), settled);

    fs::remove_file(&first).unwrap();
    fs::remove_file(&second).unwrap();
    fs::write(&first, NONEMPTY).unwrap();
    fs::write(&second, empty).unwrap();
    write_sessions_file(&db, &sessions);
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    expect_arrival(&mut watcher, "first", None);
}

#[test]
fn an_unstamped_empty_session_can_gain_its_first_message_while_another_export_stalls() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let (_lever, mut watcher, _older) = watch_stalled_session(&dir.0, &db);
    let empty = dir.0.join("export-ses_empty.json");
    fs::write(&empty, br#"{"info":{},"messages":[]}"#).unwrap();
    let sessions = json!([
        session("old", 1),
        session("new", 2),
        {"session_id":"ses_empty", "cwd":"/tmp", "title":"empty"}
    ]);
    write_sessions_file(&db, &sessions);
    expect_arrival(&mut watcher, "new", None);
    fs::write(&empty, NONEMPTY).unwrap();
    write_sessions_file(&db, &sessions);
    expect_arrival(&mut watcher, "empty", None);
}

#[test]
fn an_unstamped_export_that_writes_as_it_finishes_gets_one_recheck() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let held = hold_export(&dir.0, "slow");
    let exports = dir.0.join("exports.log");
    write_sessions_file(&db, &json!([{"session_id":"ses_slow", "cwd":"/tmp", "title":"slow"}]));
    let lever = opencode(&dir.0, &db).start(&dir.0, my_uid());
    let mut watcher = watch_empty(&lever);
    for n in 1..=2 {
        wait_until("another export", || count_lines(&exports) >= n);
        let mut output = wait_for_reader(&held);
        std::thread::sleep(Duration::from_millis(700));
        fs::write(dir.0.join("opencode.db-wal"), b"write").unwrap();
        output.write_all(br#"{"info":{},"messages":[]}"#).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(count_lines(&exports), 2);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"list"}))["threads"], json!([]));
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
    let old = json!({"session_id":"ses_old", "cwd":"/tmp", "title":"old"});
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
fn two_slow_unstamped_sessions_can_each_confirm_their_messages_despite_export_writes() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let first = hold_export(&dir.0, "first");
    let second = hold_export(&dir.0, "second");
    let sessions = json!([
        {"session_id":"ses_first", "cwd":"/tmp", "title":"first"},
        {"session_id":"ses_second", "cwd":"/tmp", "title":"second"}
    ]);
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
        wait_until("another export", || count_lines(&exports) >= n);
        let mut output = wait_for_reader(held);
        std::thread::sleep(Duration::from_millis(800));
        output.write_all(NONEMPTY).unwrap();
    }
    let first_id = expect_arrival(&mut watcher, "first", None);
    expect_arrival(&mut watcher, "second", Some(&first_id));
    assert_eq!(count_lines(&exports), 5);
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
