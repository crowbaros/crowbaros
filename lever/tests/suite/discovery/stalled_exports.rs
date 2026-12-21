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

fn wait_for_export(fifo: &Path) -> File {
    let mut writer = None;
    wait_until("OpenCode to start reading the export", || {
        writer = open(fifo, OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).ok();
        writer.is_some()
    });
    writer.unwrap().into()
}

fn watch_stalled_session(dir: &Path, db: &Path) -> (RunningLever, UnixStream, File) {
    let held = hold_export(dir, "old");
    fs::write(dir.join("export-ses_new.json"), NONEMPTY).unwrap();
    write_sessions_file(db, &json!([session("old", 1)]));
    let lever = opencode(dir, db).start(dir, my_uid());
    let mut watcher = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list","watch":true}))["threads"],
        json!([])
    );
    watcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    (lever, watcher, wait_for_export(&held))
}

fn expect_arrival(watcher: &mut UnixStream, name: &str, owned: Option<&str>) {
    loop {
        let update = read_frame(watcher).unwrap_or_else(|err| panic!("waiting for {name} on the list watch: {err}"));
        assert_eq!(update["event"], "thread-changes", "{update}");
        let mut changed = update["threads"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["thread"].as_str() != owned);
        if let Some(row) = changed.next() {
            assert_eq!(row["title"], name, "{update}");
            assert!(changed.next().is_none(), "{update}");
            return;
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
    let older = wait_for_export(&held);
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

#[test]
fn two_stalled_exports_leave_room_for_a_new_session_without_running_three_at_once() {
    let dir = TempDir::new();
    let db = dir.0.join("opencode.db");
    let second = hold_export(&dir.0, "second");
    let (_lever, mut watcher, mut older) = watch_stalled_session(&dir.0, &db);
    write_sessions_file(&db, &json!([session("old", 1), session("second", 2)]));
    let mut other = wait_for_export(&second);
    write_sessions_file(
        &db,
        &json!([session("old", 1), session("second", 2), session("new", 3)]),
    );
    watcher.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    expect_arrival(&mut watcher, "new", None);
    assert_eq!(
        other.write_all(NONEMPTY).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    older.write_all(NONEMPTY).unwrap();
    drop(older);
    expect_arrival(&mut watcher, "old", None);
    fs::remove_file(&second).unwrap();
    fs::write(&second, NONEMPTY).unwrap();
    write_sessions_file(
        &db,
        &json!([session("old", 1), session("second", 4), session("new", 3)]),
    );
    expect_arrival(&mut watcher, "second", None);
}
