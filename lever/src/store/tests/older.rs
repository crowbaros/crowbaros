use super::*;
use proptest::prelude::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const OLDER: u32 = schema::SCHEMA_VERSION - 1;
const KILLED_IN: &str = "CROWBAR_TEST_KILLED_IN";
const KILLED_AT: &str = "CROWBAR_TEST_KILLED_AT";

#[derive(Clone, Debug)]
enum Saved {
    NoMeta,
    NoVersion,
    Version(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Left {
    Closed,
    InLog,
    LeavingLog { written: bool },
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Opened,
    SetAside(String),
    Refused,
}

impl Saved {
    fn outcome(&self) -> Outcome {
        let Self::Version(text) = self else {
            return Outcome::SetAside("lever-unversioned.sqlite".into());
        };
        match text.parse::<u32>() {
            Ok(version) if version == schema::SCHEMA_VERSION => Outcome::Opened,
            Ok(version) if version < schema::SCHEMA_VERSION => Outcome::SetAside(format!("lever-v{version}.sqlite")),
            Ok(_) | Err(_) => Outcome::Refused,
        }
    }
}

struct State(PathBuf);

impl State {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("crowbar-lever-older-{}", sys::random_hex(8)));
        fs::create_dir_all(root.join("state")).unwrap();
        Self(root)
    }

    fn folder(&self) -> PathBuf {
        self.0.join("state")
    }

    fn database(&self) -> PathBuf {
        self.folder().join("lever.sqlite")
    }

    fn save(&self, saved: &Saved, threads: usize, left: Left) -> [Vec<u8>; 2] {
        static EMPTY: OnceLock<Vec<u8>> = OnceLock::new();
        let empty = EMPTY.get_or_init(|| {
            let made = self.0.join("empty.sqlite");
            Store::open(&made, 1).unwrap().close().unwrap();
            fs::read(made).unwrap()
        });
        let made = self.0.join(sys::random_hex(4));
        fs::write(&made, empty).unwrap();
        let conn = Connection::open(&made).unwrap();
        conn.execute_batch("PRAGMA synchronous = OFF; PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        for number in 0..threads {
            conn.execute(
                "INSERT INTO threads (id,title,cwd,created_at,updated_at) VALUES (?1,'Book','/',1,1)",
                [format!("t-{number}")],
            )
            .unwrap();
        }
        match saved {
            Saved::NoMeta => conn.execute_batch("DROP TABLE meta").unwrap(),
            Saved::NoVersion => conn.execute_batch("DELETE FROM meta").unwrap(),
            Saved::Version(text) => {
                conn.execute("UPDATE meta SET value=?1", [text]).unwrap();
            }
        }
        let log = sidecar(&made, "-wal");
        if left == Left::InLog {
            assert!(fs::metadata(&log).unwrap().len() > 0);
            fs::copy(&log, sidecar(&self.database(), "-wal")).unwrap();
        } else {
            conn.close().unwrap();
            assert!(!log.exists());
        }
        fs::copy(&made, self.database()).unwrap();
        let committed = self.contents();
        if let Left::LeavingLog { written } = left {
            self.stop_changing_journal(&made, "delete", written);
        }
        fs::set_permissions(self.database(), fs::Permissions::from_mode(0o644)).unwrap();
        committed
    }

    fn stop_changing_journal(&self, made: &Path, mode: &str, written: bool) {
        let kept = sidecar(made, "-kept");
        fs::write(&kept, "").unwrap();
        fs::hard_link(&kept, sidecar(made, "-journal")).unwrap();
        let conn = Connection::open(made).unwrap();
        let journal: String = conn
            .query_row(&format!("PRAGMA journal_mode = {mode}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, mode);
        conn.close().unwrap();
        assert!(!sidecar(made, "-journal").exists());
        assert!(fs::metadata(&kept).unwrap().len() > 0);
        fs::copy(&kept, sidecar(&self.database(), "-journal")).unwrap();
        if written {
            fs::copy(made, self.database()).unwrap();
        }
    }

    fn databases(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.folder())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| Path::new(name).extension().is_some_and(|kind| kind == "sqlite"))
            .collect();
        names.sort();
        names
    }

    fn contents(&self) -> [Vec<u8>; 2] {
        ["", "-wal"].map(|kind| fs::read(sidecar(&self.database(), kind)).unwrap_or_default())
    }
}

impl Drop for State {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.folder(), fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn without_a_log(database: &Path) -> Connection {
    let conn = Connection::open(database).unwrap();
    let journal: String = conn
        .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal, "delete");
    conn
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let give_up = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < give_up, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn start_writer(database: &Path, journal: &str) -> Child {
    let module = module_path!().split_once("::").unwrap().1;
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::an_older_store_whose_writer_is_killed_during_the_wait_keeps_what_was_committed"),
            "--test-threads=1",
        ])
        .env(KILLED_IN, journal)
        .env(KILLED_AT, database)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    until("the writer opens the store", || sidecar(database, "-open").exists());
    child
}

fn write_until_killed(database: &Path, journal: &str) {
    let conn = Connection::open(database).unwrap();
    conn.busy_timeout(Duration::from_secs(20)).unwrap();
    fs::write(sidecar(database, "-open"), "").unwrap();
    until("the log is finished", || {
        !sidecar(database, "-wal").exists()
            && !sidecar(database, "-journal").exists()
            && fs::read(database).unwrap()[18] == 1
    });
    std::thread::sleep(Duration::from_millis(300));
    let before = fs::metadata(database).unwrap().len();
    conn.execute_batch(match journal {
        "-journal" => "PRAGMA cache_size = 5; BEGIN IMMEDIATE; UPDATE threads SET title = hex(randomblob(2000));",
        _ => "PRAGMA journal_mode = WAL; UPDATE threads SET title = 'Revised';",
    })
    .unwrap();
    assert!(fs::metadata(sidecar(database, journal)).unwrap().len() > 0);
    assert!(journal == "-wal" || fs::metadata(database).unwrap().len() > before);
    fs::write(sidecar(database, "-written"), "").unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

fn titles_in(database: &Path) -> Vec<String> {
    let conn = Connection::open(database).unwrap();
    let sound: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(sound, "ok");
    let mut all = conn.prepare("SELECT title FROM threads").unwrap();
    all.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn threads_in(database: &Path) -> usize {
    let conn = Connection::open(database).unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM threads", [], |r| r.get(0))
        .unwrap();
    usize::try_from(count).unwrap()
}

fn shape(database: &Path) -> Vec<(String, String)> {
    let conn = Connection::open(database).unwrap();
    let mut all = conn
        .prepare("SELECT name,coalesce(sql,'') FROM sqlite_master ORDER BY name")
        .unwrap();
    all.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn saved() -> impl Strategy<Value = Saved> {
    let near = schema::SCHEMA_VERSION - 2..=schema::SCHEMA_VERSION + 2;
    prop_oneof![
        1 => Just(Saved::NoMeta),
        1 => Just(Saved::NoVersion),
        3 => near.prop_map(|version| Saved::Version(version.to_string())),
        2 => any::<u32>().prop_map(|version| Saved::Version(version.to_string())),
        2 => (0..schema::SCHEMA_VERSION).prop_map(|version| Saved::Version(version.to_string())),
        2 => "[0-9a-z+. -]{0,12}".prop_map(Saved::Version),
    ]
}

fn left() -> impl Strategy<Value = Left> {
    prop_oneof![
        Just(Left::Closed),
        Just(Left::InLog),
        any::<bool>().prop_map(|written| Left::LeavingLog { written }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn a_saved_store_is_opened_set_aside_or_refused_by_its_version_and_keeps_every_row(
        saved in saved(), threads in 1..12_usize, left in left(),
    ) {
        let state = State::new();
        let committed = state.save(&saved, threads, left);
        let database = state.database();
        let found = Store::open_or_replace(&database, 2);
        match saved.outcome() {
            Outcome::Opened => {
                let (store, set_aside) = found.unwrap();
                prop_assert_eq!(set_aside, None);
                prop_assert_eq!(store.list_threads().unwrap().len(), threads);
                store.close().unwrap();
                prop_assert_eq!(state.databases(), ["lever.sqlite"]);
            }
            Outcome::SetAside(name) => {
                let (store, set_aside) = found.unwrap();
                let kept = state.folder().canonicalize().unwrap().join(&name);
                prop_assert_eq!(set_aside.as_ref(), Some(&kept));
                prop_assert!(store.list_threads().unwrap().is_empty());
                prop_assert_eq!(state.databases(), [name.as_str(), "lever.sqlite"]);
                for kind in ["-wal", "-shm", "-journal"] {
                    prop_assert!(!sidecar(&kept, kind).exists(), "{}", kind);
                }
                prop_assert_eq!(fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
                prop_assert_eq!(threads_in(&kept), threads);
                store.close().unwrap();
                let (again, set_aside) = Store::open_or_replace(&database, 3).unwrap();
                prop_assert_eq!(set_aside, None);
                again.close().unwrap();
                prop_assert_eq!(state.databases(), [name.as_str(), "lever.sqlite"]);
            }
            Outcome::Refused => {
                prop_assert!(found.is_err());
                prop_assert!(state.contents() == committed);
                prop_assert!(!sidecar(&database, "-journal").exists());
                prop_assert_eq!(state.databases(), ["lever.sqlite"]);
                prop_assert_eq!(fs::metadata(&database).unwrap().permissions().mode() & 0o777, 0o644);
                prop_assert_eq!(threads_in(&database), threads);
            }
        }
    }
}

#[test]
fn no_store_and_an_empty_file_become_a_new_store_that_opens_again_unaltered() {
    for empty_file in [false, true] {
        let state = State::new();
        if empty_file {
            fs::write(state.database(), "").unwrap();
        }
        let (store, set_aside) = Store::open_or_replace(&state.database(), 1).unwrap();
        assert_eq!(set_aside, None);
        begin_thread(&store, "book", "Chapter");
        store.close().unwrap();
        let before = shape(&state.database());
        let (store, set_aside) = Store::open_or_replace(&state.database(), 2).unwrap();
        assert_eq!(set_aside, None);
        assert_eq!(store.list_threads().unwrap().len(), 1);
        store.close().unwrap();
        assert_eq!(shape(&state.database()), before);
        assert_eq!(state.databases(), ["lever.sqlite"]);
    }
}

#[test]
fn a_new_store_stopped_before_its_first_write_ended_opens_empty() {
    let state = State::new();
    state.stop_changing_journal(&state.0.join("made.sqlite"), "wal", true);
    assert!(fs::metadata(state.database()).unwrap().len() > 0);
    let (store, set_aside) = Store::open_or_replace(&state.database(), 1).unwrap();
    assert_eq!(set_aside, None);
    assert!(store.list_threads().unwrap().is_empty());
    begin_thread(&store, "book", "Chapter");
    store.close().unwrap();
    assert_eq!(state.databases(), ["lever.sqlite"]);
    assert_eq!(threads_in(&state.database()), 1);
}

#[test]
fn every_store_of_the_same_older_version_gets_a_name_nothing_has() {
    let state = State::new();
    let version = Saved::Version(OLDER.to_string());
    let name = |rest: &str| format!("lever-v{OLDER}{rest}");
    fs::write(state.folder().join(name("-2.sqlite")), "something else").unwrap();
    fs::write(state.folder().join(name("-4.sqlite-wal")), "a log left behind").unwrap();
    let links = [name("-5.sqlite-wal"), name("-6.sqlite-journal"), name("-7.sqlite")];
    for link in &links {
        symlink("nothing here", state.folder().join(link)).unwrap();
    }
    let names = [(1, ".sqlite"), (2, "-3.sqlite"), (3, "-8.sqlite")];
    for (threads, kept) in names {
        state.save(&version, threads, Left::InLog);
        let (store, set_aside) = Store::open_or_replace(&state.database(), 2).unwrap();
        assert_eq!(
            set_aside.unwrap().file_name().unwrap().to_str(),
            Some(name(kept).as_str())
        );
        store.close().unwrap();
    }
    for (threads, kept) in names {
        assert_eq!(threads_in(&state.folder().join(name(kept))), threads);
    }
    assert_eq!(
        fs::read(state.folder().join(name("-2.sqlite"))).unwrap(),
        b"something else"
    );
    assert_eq!(
        fs::read(state.folder().join(name("-4.sqlite-wal"))).unwrap(),
        b"a log left behind"
    );
    for link in &links {
        assert_eq!(
            fs::read_link(state.folder().join(link)).unwrap(),
            Path::new("nothing here")
        );
    }
}

#[test]
fn an_older_store_that_cannot_be_renamed_stays_where_it_is_with_every_row() {
    let state = State::new();
    state.save(&Saved::Version(OLDER.to_string()), 4, Left::Closed);
    without_a_log(&state.database()).close().unwrap();
    let before = state.contents();
    fs::set_permissions(state.folder(), fs::Permissions::from_mode(0o500)).unwrap();
    let error = Store::open_or_replace(&state.database(), 2)
        .err()
        .expect("the store cannot be renamed");
    assert!(error.contains("could not set aside"), "{error}");
    fs::set_permissions(state.folder(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(state.contents() == before);
    assert_eq!(state.databases(), ["lever.sqlite"]);
    assert_eq!(threads_in(&state.database()), 4);

    let (_store, set_aside) = Store::open_or_replace(&state.database(), 3).unwrap();
    assert_eq!(threads_in(&set_aside.unwrap()), 4);
}

#[test]
fn an_older_store_whose_log_cannot_be_finished_stays_where_it_is_with_every_row() {
    let state = State::new();
    state.save(&Saved::Version(OLDER.to_string()), 4, Left::InLog);
    let reader = Connection::open(state.database()).unwrap();
    let read: i64 = reader
        .query_row("SELECT count(*) FROM threads", [], |r| r.get(0))
        .unwrap();
    assert_eq!(read, 4);
    let error = Store::open_or_replace(&state.database(), 2)
        .err()
        .expect("another program has the store open");
    assert!(error.contains("could not set aside"), "{error}");
    assert_eq!(state.databases(), ["lever.sqlite"]);
    assert_eq!(threads_in(&state.database()), 4);
    reader.close().unwrap();

    let (_store, set_aside) = Store::open_or_replace(&state.database(), 3).unwrap();
    assert_eq!(threads_in(&set_aside.unwrap()), 4);
}

#[test]
fn an_older_store_another_program_has_open_stays_where_it_is_until_it_is_closed() {
    let cases = [
        (true, "BEGIN IMMEDIATE; UPDATE threads SET title='Revised';", "COMMIT"),
        (true, "SELECT * FROM threads", "UPDATE threads SET title='Revised'"),
        (false, "", "UPDATE threads SET title='Revised'"),
    ];
    std::thread::scope(|scope| {
        for (no_log, before, after) in cases {
            scope.spawn(move || {
                let state = State::new();
                state.save(&Saved::Version(OLDER.to_string()), 4, Left::Closed);
                let other = if no_log {
                    without_a_log(&state.database())
                } else {
                    Connection::open(state.database()).unwrap()
                };
                other.execute_batch(before).unwrap();
                let error = Store::open_or_replace(&state.database(), 2)
                    .err()
                    .expect("another program has the store open");
                assert!(error.contains("another program has it open"), "{error}");
                assert_eq!(state.databases(), ["lever.sqlite"]);
                other.execute_batch(after).unwrap();
                other.close().unwrap();

                let (store, set_aside) = Store::open_or_replace(&state.database(), 3).unwrap();
                assert!(store.list_threads().unwrap().is_empty());
                let kept = set_aside.unwrap();
                let revised: i64 = Connection::open(&kept)
                    .unwrap()
                    .query_row("SELECT count(*) FROM threads WHERE title='Revised'", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(revised, 4);
                for left in [
                    sidecar(&state.database(), "-journal"),
                    sidecar(&kept, "-journal"),
                    sidecar(&kept, "-wal"),
                ] {
                    assert!(!left.exists(), "{}", left.display());
                }
            });
        }
    });
}

#[test]
fn an_older_store_whose_writer_is_killed_during_the_wait_keeps_what_was_committed() {
    if let Some(database) = std::env::var_os(KILLED_AT) {
        write_until_killed(Path::new(&database), &std::env::var(KILLED_IN).unwrap());
        return;
    }
    std::thread::scope(|scope| {
        for (journal, title) in [("-journal", "Book"), ("-wal", "Revised")] {
            for linked in [false, true] {
                scope.spawn(move || {
                    let state = State::new();
                    state.save(&Saved::Version(OLDER.to_string()), 300, Left::InLog);
                    let mut written = state.database();
                    if linked {
                        written = state.0.join("elsewhere.sqlite");
                        for kind in ["", "-wal"] {
                            fs::rename(sidecar(&state.database(), kind), sidecar(&written, kind)).unwrap();
                        }
                        symlink(&written, state.database()).unwrap();
                    }
                    let mut writer = start_writer(&written, journal);
                    let left = sidecar(&written, journal);
                    let killed = std::thread::spawn(move || {
                        until("the writer writes", || sidecar(&written, "-written").exists());
                        writer.kill().unwrap();
                        writer.wait().unwrap();
                    });
                    let opened = Store::open_or_replace(&state.database(), 2);
                    killed.join().unwrap();
                    let (store, set_aside) = opened.unwrap();
                    assert!(store.list_threads().unwrap().is_empty());
                    assert!(!linked || !left.exists(), "{journal}");
                    assert_eq!(titles_in(&set_aside.unwrap()), vec![title; 300], "{journal} {linked}");
                });
            }
        }
    });
}

#[test]
fn an_older_store_beside_a_journal_another_program_kept_is_set_aside() {
    for mode in ["persist", "truncate"] {
        let state = State::new();
        state.save(&Saved::Version(OLDER.to_string()), 4, Left::Closed);
        let other = without_a_log(&state.database());
        other
            .query_row(&format!("PRAGMA journal_mode = {mode}"), [], |_| Ok(()))
            .unwrap();
        other.execute_batch("UPDATE threads SET title = 'Revised'").unwrap();
        other.close().unwrap();
        assert!(sidecar(&state.database(), "-journal").exists());

        let (_store, set_aside) = Store::open_or_replace(&state.database(), 2).unwrap();
        assert_eq!(titles_in(&set_aside.unwrap()), ["Revised"; 4], "{mode}");
        assert!(!sidecar(&state.database(), "-journal").exists());
    }
}
