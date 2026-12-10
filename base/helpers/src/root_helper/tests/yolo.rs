use super::super::yolo::{
    MAX_TIMED_SECONDS, Recorded, YoloRecord, is_safe_account, mode_of_rule, notafter, notafter_seconds, rule_for,
    visudo_check_with,
};
use super::super::yolo_link::YoloLink;
use super::TempSocket;
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::root_helper::{FULCRUM_ASK_VERSION, MAX_REQUEST_FRAME, YoloMode};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const ACCOUNT: &str = "crowbar";
/// The deadline the contract's timed messages carry.
pub(super) const UNTIL: u64 = 1_765_310_400;
pub(super) const UNTIL_RULE: &str = "crowbar ALL=(ALL:ALL) NOTAFTER=20251209200000Z NOPASSWD: ALL\n";
pub(super) const UNTIL_OFF_RULE: &str = "crowbar ALL=(ALL:ALL) NOPASSWD: ALL\n";

/// A sudoers directory of the test's own, with YOLO mode's rule in it.
pub(super) struct Rig {
    _dir: tempfile::TempDir,
    pub(super) rule: PathBuf,
    pub(super) owner: (u32, u32),
    pub(super) logs: Arc<Mutex<Vec<String>>>,
    /// Each candidate checked: its path, text, and mode when checked.
    pub(super) checked: Arc<Mutex<Vec<(PathBuf, String, u32)>>>,
    pub(super) refuse: Arc<AtomicBool>,
    /// How many times the rule's directory was synced.
    pub(super) syncs: Arc<AtomicUsize>,
    pub(super) fail_sync: Arc<AtomicBool>,
}

impl Rig {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let meta = fs::metadata(dir.path()).unwrap();
        Self {
            rule: dir.path().join("90-crowbaros-yolo"),
            owner: (meta.uid(), meta.gid()),
            _dir: dir,
            logs: Arc::default(),
            checked: Arc::default(),
            refuse: Arc::default(),
            syncs: Arc::default(),
            fail_sync: Arc::default(),
        }
    }

    pub(super) fn record_for(&self, account: &str) -> YoloRecord {
        let checked = Arc::clone(&self.checked);
        let refuse = Arc::clone(&self.refuse);
        let logs = Arc::clone(&self.logs);
        let syncs = Arc::clone(&self.syncs);
        let fail_sync = Arc::clone(&self.fail_sync);
        let dir = self.rule.parent().unwrap().to_path_buf();
        YoloRecord::new(
            self.rule.clone(),
            account.into(),
            self.owner,
            Box::new(move |candidate: &Path| {
                let mode = fs::metadata(candidate).unwrap().permissions().mode() & 0o7777;
                let text = fs::read_to_string(candidate).unwrap();
                checked.lock().unwrap().push((candidate.to_path_buf(), text, mode));
                if refuse.load(Ordering::Relaxed) {
                    Err("visudo refused the rule: syntax error".into())
                } else {
                    Ok(())
                }
            }),
            Box::new(move |line: &str| logs.lock().unwrap().push(line.to_string())),
        )
        .with_dir_sync(Box::new(move |synced: &Path| {
            assert_eq!(synced, dir);
            syncs.fetch_add(1, Ordering::Relaxed);
            if fail_sync.load(Ordering::Relaxed) {
                Err(std::io::Error::other("sync failed"))
            } else {
                Ok(())
            }
        }))
    }

    pub(super) fn record(&self) -> YoloRecord {
        self.record_for(ACCOUNT)
    }

    pub(super) fn place(&self, text: &str, mode: u32) {
        let _ = fs::remove_file(&self.rule);
        fs::write(&self.rule, text).unwrap();
        fs::set_permissions(&self.rule, fs::Permissions::from_mode(mode)).unwrap();
    }

    pub(super) fn text(&self) -> Option<String> {
        fs::read_to_string(&self.rule).ok()
    }

    pub(super) fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().clone()
    }

    pub(super) fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.rule.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

/// YOLO mode's link, running on its own thread against `socket` until
/// dropped.
pub(super) struct Linked {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub(super) clock: Arc<AtomicU64>,
}

impl Linked {
    pub(super) fn start(socket: &Path, record: YoloRecord, now: u64, logs: &Arc<Mutex<Vec<String>>>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(AtomicU64::new(now));
        let read_clock = Arc::clone(&clock);
        let logs = Arc::clone(logs);
        let link = YoloLink {
            fulcrum_socket: socket.to_path_buf(),
            record: Arc::new(record),
            now: Box::new(move || read_clock.load(Ordering::Relaxed)),
            poll: Duration::from_millis(20),
            retry: Duration::from_millis(50),
            log: Box::new(move |line: &str| logs.lock().unwrap().push(line.to_string())),
        };
        let keep = Arc::clone(&stop);
        let thread = std::thread::spawn(move || link.keep(&keep));
        Self {
            stop,
            thread: Some(thread),
            clock,
        }
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

/// Plays Fulcrum's end: takes the link's connection within a few seconds
/// and answers its version.
pub(super) fn accept_link(listener: &UnixListener) -> FramedStream {
    listener.set_nonblocking(true).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("the link did not connect: {err}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
    let stated: Value = framed.read_frame_before(deadline).unwrap();
    assert_eq!(stated, json!({ "version": FULCRUM_ASK_VERSION }));
    framed.write_frame_before(&stated, deadline).unwrap();
    framed
}

pub(super) fn next_request(fulcrum: &mut FramedStream) -> Value {
    fulcrum
        .read_frame_before(Instant::now() + Duration::from_secs(5))
        .unwrap()
}

#[test]
fn a_timed_rule_carries_sudos_notafter_in_utc_and_reads_back_only_as_written() {
    for (until, stamp) in [
        (UNTIL, "20251209200000Z"),
        (0, "19700101000000Z"),
        (951_782_400, "20000229000000Z"),
        (1_709_164_800, "20240229000000Z"),
        (4_102_444_799, "20991231235959Z"),
    ] {
        assert_eq!(notafter(until), stamp);
        assert_eq!(notafter_seconds(stamp), Some(until), "{stamp}");
    }
    for bad in [
        "20251209200000",
        "2025120920000Z",
        "20251309200000Z",
        "20250229000000Z",
        "20251209240000Z",
        "20251209206000Z",
        "19691231235959Z",
        "2025120920000aZ",
        "+0251209200000Z",
    ] {
        assert_eq!(notafter_seconds(bad), None, "{bad}");
    }

    assert_eq!(
        rule_for(ACCOUNT, YoloMode::Timed { until: UNTIL }).as_deref(),
        Some(UNTIL_RULE)
    );
    assert_eq!(rule_for(ACCOUNT, YoloMode::UntilOff).as_deref(), Some(UNTIL_OFF_RULE));
    assert_eq!(rule_for(ACCOUNT, YoloMode::Off), None);
    assert_eq!(
        mode_of_rule(ACCOUNT, UNTIL_RULE),
        Some(YoloMode::Timed { until: UNTIL })
    );
    assert_eq!(mode_of_rule(ACCOUNT, UNTIL_OFF_RULE), Some(YoloMode::UntilOff));
    for bad in [
        "crowbar ALL=(ALL:ALL) NOPASSWD: ALL",
        "crowbar ALL=(ALL:ALL) NOPASSWD: ALL\n\n",
        "crowbar  ALL=(ALL:ALL) NOPASSWD: ALL\n",
        "other ALL=(ALL:ALL) NOPASSWD: ALL\n",
        "%wheel ALL=(ALL:ALL) NOPASSWD: ALL\n",
        "crowbar ALL=(ALL:ALL) NOPASSWD: ALL\ncrowbar ALL=(ALL:ALL) NOPASSWD: ALL\n",
        "crowbar ALL=(ALL:ALL) NOTAFTER=20251309200000Z NOPASSWD: ALL\n",
        "crowbar ALL=(ALL:ALL) NOTBEFORE=20251209200000Z NOPASSWD: ALL\n",
        "crowbar ALL=(ALL:ALL) NOTAFTER=20251209200000Z  NOPASSWD: ALL\n",
        "crowbar ALL=(ALL:ALL) NOPASSWD: /usr/bin/true\n",
        "Defaults:crowbar !authenticate\n",
        "",
    ] {
        assert_eq!(mode_of_rule(ACCOUNT, bad), None, "{bad:?}");
    }
}

#[test]
fn a_rule_names_only_a_safe_lower_case_account() {
    for good in ["crowbar", "_crowbar", "jim-2", "a", &"a".repeat(32)] {
        assert!(is_safe_account(good), "{good}");
    }
    for bad in [
        "",
        "Crowbar",
        "2crowbar",
        "-crowbar",
        "crow bar",
        "crowbar\n",
        "%wheel",
        "crowbar,root",
        "ALL",
        "crowbär",
        &"a".repeat(33),
    ] {
        assert!(!is_safe_account(bad), "{bad:?}");
        assert_eq!(rule_for(bad, YoloMode::UntilOff), None, "{bad:?}");
    }

    let rig = Rig::new();
    let record = rig.record_for("Crowbar ALL");
    assert!(record.set(YoloMode::UntilOff, UNTIL).is_err());
    assert_eq!(rig.text(), None);
    assert!(rig.checked.lock().unwrap().is_empty());
}

#[test]
fn turning_yolo_mode_on_writes_the_rule_through_a_checked_candidate_and_off_removes_it() {
    let rig = Rig::new();
    let record = rig.record();
    let now = UNTIL - 3600;
    assert_eq!(record.read(), Recorded::Mode(YoloMode::Off));
    assert!(!record.is_on(now));

    record.set(YoloMode::Timed { until: UNTIL }, now).unwrap();
    assert_eq!(rig.text().as_deref(), Some(UNTIL_RULE));
    let meta = fs::symlink_metadata(&rig.rule).unwrap();
    assert_eq!(meta.mode() & 0o7777, 0o440);
    assert_eq!((meta.uid(), meta.gid()), rig.owner);
    let checked = rig.checked.lock().unwrap().clone();
    let [(candidate, text, mode)] = checked.as_slice() else {
        panic!("one candidate was not checked: {checked:?}");
    };
    assert_eq!(candidate.parent(), rig.rule.parent());
    assert!(candidate.file_name().unwrap().to_str().unwrap().contains('.'));
    assert_eq!((text.as_str(), *mode), (UNTIL_RULE, 0o440));
    assert_eq!(rig.files(), ["90-crowbaros-yolo"]);
    assert_eq!(record.read(), Recorded::Mode(YoloMode::Timed { until: UNTIL }));
    assert!(record.is_on(now));
    assert!(!record.is_on(UNTIL));
    assert_eq!(record.says(now), YoloMode::Timed { until: UNTIL });

    record.set(YoloMode::UntilOff, now).unwrap();
    assert_eq!(rig.text().as_deref(), Some(UNTIL_OFF_RULE));
    assert!(record.is_on(u64::MAX));
    assert_eq!(record.says(u64::MAX), YoloMode::UntilOff);

    record.set(YoloMode::Off, now).unwrap();
    assert_eq!(rig.text(), None);
    assert!(rig.files().is_empty());
    record.set(YoloMode::Off, now).unwrap();
    assert_eq!(record.says(now), YoloMode::Off);
}

#[test]
fn a_rule_the_check_refuses_never_takes_effect_and_leaves_no_candidate() {
    let rig = Rig::new();
    let record = rig.record();
    record.set(YoloMode::UntilOff, UNTIL).unwrap();
    rig.refuse.store(true, Ordering::Relaxed);

    let refused = record.set(YoloMode::Timed { until: UNTIL + 60 }, UNTIL);

    assert!(refused.unwrap_err().contains("visudo refused"));
    assert_eq!(rig.text().as_deref(), Some(UNTIL_OFF_RULE));
    assert_eq!(rig.files(), ["90-crowbaros-yolo"]);
}

#[test]
fn a_timed_yolo_mode_must_end_after_now_and_within_a_day() {
    let rig = Rig::new();
    let record = rig.record();
    let now = UNTIL;
    for until in [
        now - 1,
        now,
        now + MAX_TIMED_SECONDS + 1,
        now + 24 * 60 * 60 + 15 * 60,
        u64::MAX,
    ] {
        assert!(record.set(YoloMode::Timed { until }, now).is_err(), "{until}");
        assert_eq!(rig.text(), None, "{until}");
    }
    for until in [now + 1, now + 24 * 60 * 60, now + MAX_TIMED_SECONDS] {
        record.set(YoloMode::Timed { until }, now).unwrap();
    }
}

#[test]
fn a_timed_rule_past_its_deadline_is_removed_and_is_off() {
    let rig = Rig::new();
    let record = rig.record();
    record.set(YoloMode::Timed { until: UNTIL }, UNTIL - 60).unwrap();

    assert!(!record.is_on(UNTIL));
    assert!(rig.text().is_some(), "reading whether it is on changes nothing");
    assert_eq!(record.says(UNTIL), YoloMode::Off);
    assert_eq!(rig.text(), None);
    assert!(
        rig.logs().iter().any(|line| line.contains("off:deadline")),
        "{:?}",
        rig.logs()
    );
}

#[test]
fn a_file_the_root_helper_did_not_write_is_removed_when_read_for_fulcrum_and_never_lifts_the_password() {
    for (text, mode) in [
        ("crowbar ALL=(ALL) NOPASSWD: ALL\n", 0o440),
        ("crowbar  ALL=(ALL:ALL) NOPASSWD: ALL\n", 0o440),
        ("Defaults:crowbar !authenticate\n", 0o440),
        (UNTIL_OFF_RULE, 0o644),
        (UNTIL_OFF_RULE, 0o600),
        (UNTIL_OFF_RULE, 0o400),
    ] {
        let rig = Rig::new();
        let record = rig.record();
        rig.place(text, mode);

        assert!(matches!(record.read(), Recorded::Unknown(_)), "{text:?} {mode:o}");
        assert!(!record.is_on(UNTIL), "{text:?} {mode:o}");
        assert_eq!(
            rig.text().as_deref(),
            Some(text),
            "reading whether it is on changes nothing"
        );
        assert_eq!(record.says(UNTIL), YoloMode::Off, "{text:?} {mode:o}");
        assert_eq!(rig.text(), None, "{text:?} {mode:o}");
        assert!(
            rig.logs()
                .iter()
                .any(|line| line.starts_with("op=yolo outcome=unknown_record:removed detail=")),
            "{:?}",
            rig.logs()
        );
    }

    let rig = Rig::new();
    let record = rig.record();
    let elsewhere = rig.rule.with_file_name("elsewhere");
    fs::write(&elsewhere, UNTIL_OFF_RULE).unwrap();
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o440)).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &rig.rule).unwrap();
    assert!(matches!(record.read(), Recorded::Unknown(_)));
    assert!(!record.is_on(UNTIL));
    assert_eq!(record.says(UNTIL), YoloMode::Off);
    assert!(fs::symlink_metadata(&rig.rule).is_err(), "the link is gone");
    assert_eq!(
        fs::read_to_string(&elsewhere).unwrap(),
        UNTIL_OFF_RULE,
        "and nothing it named"
    );
}

#[test]
fn an_unknown_file_the_root_helper_cannot_remove_is_told_off_and_logged_as_still_there() {
    let rig = Rig::new();
    let record = rig.record();
    rig.place("crowbar ALL=(ALL) NOPASSWD: ALL\n", 0o440);
    let dir = rig.rule.parent().unwrap().to_path_buf();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();

    let told = record.says(UNTIL);
    let left = rig.text();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if left.is_none() {
        eprintln!("skipped: this account removes files from a read-only directory");
        return;
    }

    assert_eq!(told, YoloMode::Off);
    assert!(!record.is_on(UNTIL));
    let logs = rig.logs();
    assert!(
        logs.iter()
            .any(|line| line.starts_with("op=yolo outcome=unknown_record:remove_failed ")),
        "{logs:?}"
    );
    assert!(
        logs.iter()
            .any(|line| line.contains("unknown_record:still_there") && line.contains("sudo may still obey")),
        "{logs:?}"
    );
    record.set(YoloMode::Off, UNTIL).unwrap();
    assert_eq!(rig.text(), None, "the person's off removes it");
}

#[test]
fn what_sudo_does_not_read_at_the_rules_path_is_left_and_off() {
    let rig = Rig::new();
    let record = rig.record();
    fs::create_dir(&rig.rule).unwrap();

    assert_eq!(record.says(UNTIL), YoloMode::Off);
    assert!(rig.rule.is_dir());
    assert!(
        rig.logs().iter().any(|line| line.contains("unknown_record:left")),
        "{:?}",
        rig.logs()
    );
}

#[test]
fn the_persons_on_or_off_replaces_or_removes_a_file_the_root_helper_did_not_write() {
    for (text, mode) in [("crowbar ALL=(ALL) NOPASSWD: ALL\n", 0o440), (UNTIL_OFF_RULE, 0o644)] {
        let rig = Rig::new();
        let record = rig.record();
        rig.place(text, mode);
        record.set(YoloMode::Off, UNTIL).unwrap();
        assert_eq!(rig.text(), None, "the person's off removes it");

        rig.place(text, mode);
        record.set(YoloMode::UntilOff, UNTIL).unwrap();
        assert_eq!(
            rig.text().as_deref(),
            Some(UNTIL_OFF_RULE),
            "the person's on replaces it"
        );
        assert!(
            rig.logs().iter().any(|line| line.contains("unknown_record:replaced")),
            "{:?}",
            rig.logs()
        );
    }
}

#[test]
fn a_timed_rule_past_its_deadline_is_removed_while_fulcrum_is_away() {
    let rig = Rig::new();
    let record = rig.record();
    record.set(YoloMode::Timed { until: UNTIL }, UNTIL - 60).unwrap();
    let socket = TempSocket::new("yolo-away");
    let link = Linked::start(&socket.0, record, UNTIL - 60, &rig.logs);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(rig.text().as_deref(), Some(UNTIL_RULE), "before its deadline it stays");

    link.clock.store(UNTIL, Ordering::Relaxed);

    let until = Instant::now() + Duration::from_secs(2);
    while rig.text().is_some() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rig.text(), None);
    assert!(
        rig.logs().iter().any(|line| line.contains("off:deadline")),
        "{:?}",
        rig.logs()
    );
}

#[test]
fn fulcrum_is_told_off_on_connecting_once_an_unknown_file_is_removed() {
    let rig = Rig::new();
    rig.place(UNTIL_OFF_RULE, 0o600);
    let socket = TempSocket::new("yolo-unknown");
    let listener = UnixListener::bind(&socket.0).unwrap();
    let _link = Linked::start(&socket.0, rig.record(), UNTIL, &rig.logs);

    let mut fulcrum = accept_link(&listener);

    assert_eq!(next_request(&mut fulcrum), json!({ "op": "yolo", "state": "off" }));
    assert_eq!(rig.text(), None);
}

fn visudo() -> Option<&'static str> {
    ["/usr/bin/visudo", "/usr/sbin/visudo"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}

#[test]
fn visudo_takes_both_rules_the_root_helper_writes_and_refuses_a_broken_one() {
    let Some(visudo) = visudo() else {
        eprintln!("skipped: no visudo in /usr/bin or /usr/sbin");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let check = |name: &str, text: &str| {
        let path = dir.path().join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o440)).unwrap();
        visudo_check_with(visudo, &path)
    };
    for (name, mode) in [
        ("until-off", YoloMode::UntilOff),
        ("timed", YoloMode::Timed { until: UNTIL }),
    ] {
        let rule = rule_for(ACCOUNT, mode).unwrap();
        assert_eq!(check(name, &rule), Ok(()), "{rule:?}");
    }
    for (name, broken) in [
        ("no-colon", "crowbar ALL=(ALL:ALL) NOPASSWD ALL\n"),
        (
            "short-stamp",
            "crowbar ALL=(ALL:ALL) NOTAFTER=2025120920000Z NOPASSWD: ALL\n",
        ),
    ] {
        let refused = check(name, broken).unwrap_err();
        assert!(refused.contains(&format!("{name}:1:")), "{broken:?}: {refused}");
    }
}

#[test]
fn every_removal_syncs_the_rules_directory_and_a_failed_sync_is_a_failed_removal() {
    let rig = Rig::new();
    let record = rig.record();
    let synced = || rig.syncs.load(Ordering::Relaxed);

    record.set(YoloMode::UntilOff, UNTIL).unwrap();
    let before = synced();
    record.set(YoloMode::Off, UNTIL).unwrap();
    assert_eq!((rig.text(), synced()), (None, before + 1), "turning it off");

    record.set(YoloMode::Timed { until: UNTIL }, UNTIL - 60).unwrap();
    let before = synced();
    assert_eq!(record.says(UNTIL), YoloMode::Off);
    assert_eq!((rig.text(), synced()), (None, before + 1), "its deadline");

    rig.place("crowbar ALL=(ALL) NOPASSWD: ALL\n", 0o440);
    let before = synced();
    assert_eq!(record.says(UNTIL), YoloMode::Off);
    assert_eq!((rig.text(), synced()), (None, before + 1), "an unknown file");

    record.set(YoloMode::UntilOff, UNTIL).unwrap();
    rig.fail_sync.store(true, Ordering::Relaxed);
    let refused = record.set(YoloMode::Off, UNTIL).unwrap_err();
    assert!(refused.contains("sync"), "{refused}");

    rig.place("crowbar ALL=(ALL) NOPASSWD: ALL\n", 0o440);
    assert_eq!(
        record.says(UNTIL),
        YoloMode::Off,
        "an unknown file whose removal may not last is never told on"
    );
    assert!(
        rig.logs()
            .iter()
            .any(|line| line.contains("unknown_record:remove_failed")),
        "{:?}",
        rig.logs()
    );

    rig.fail_sync.store(false, Ordering::Relaxed);
    record.set(YoloMode::Timed { until: UNTIL }, UNTIL - 60).unwrap();
    rig.fail_sync.store(true, Ordering::Relaxed);
    assert_eq!(record.says(UNTIL), YoloMode::Off);
    assert!(
        rig.logs()
            .iter()
            .any(|line| line.contains("outcome=error:remove_failed")),
        "{:?}",
        rig.logs()
    );
}

#[test]
fn a_fifo_at_the_rules_path_is_read_as_unknown_without_waiting_on_it() {
    let rig = Rig::new();
    let made = std::process::Command::new("mkfifo").arg(&rig.rule).status();
    if !made.is_ok_and(|status| status.success()) {
        eprintln!("skipped: no mkfifo");
        return;
    }
    let record = rig.record();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let read = record.read();
        let told = record.says(UNTIL);
        tx.send((read, told)).unwrap();
    });

    let (read, told) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("reading the record waited on a FIFO");
    assert!(matches!(read, Recorded::Unknown(_)), "{read:?}");
    assert_eq!(told, YoloMode::Off);
}

#[test]
fn a_rule_the_root_helper_cannot_read_is_never_removed_for_it_and_is_off() {
    let rig = Rig::new();
    let record = rig.record();
    record.set(YoloMode::Timed { until: UNTIL }, UNTIL - 60).unwrap();
    fs::set_permissions(&rig.rule, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&rig.rule).is_ok() {
        eprintln!("skipped: this account reads a file of mode 0000");
        return;
    }

    assert!(matches!(record.read(), Recorded::Unreadable(_)), "{:?}", record.read());
    assert!(!record.is_on(UNTIL - 60));
    assert_eq!(record.says(UNTIL - 60), YoloMode::Off);
    assert!(rig.rule.exists(), "a rule it could not read is left");
    assert!(
        rig.logs()
            .iter()
            .any(|line| line.starts_with("op=yolo outcome=unreadable_record:left detail=")),
        "{:?}",
        rig.logs()
    );
    assert!(
        !rig.logs().iter().any(|line| line.contains("unknown_record")),
        "{:?}",
        rig.logs()
    );

    record.set(YoloMode::Off, UNTIL - 60).unwrap();
    assert!(!rig.rule.exists(), "the person's off removes it");
    assert!(
        rig.logs()
            .iter()
            .any(|line| line.starts_with("op=yolo outcome=unreadable_record:removed ")),
        "{:?}",
        rig.logs()
    );
}

#[test]
fn replacing_an_unknown_file_is_logged_only_once_it_is_done_and_a_failure_as_a_failure() {
    let rig = Rig::new();
    let record = rig.record();
    rig.place("crowbar ALL=(ALL) NOPASSWD: ALL\n", 0o440);
    rig.refuse.store(true, Ordering::Relaxed);

    assert!(record.set(YoloMode::UntilOff, UNTIL).is_err());

    let logs = rig.logs();
    assert!(
        logs.iter()
            .any(|line| line.starts_with("op=yolo outcome=unknown_record:replace_failed ")),
        "{logs:?}"
    );
    assert!(
        !logs.iter().any(|line| line.contains("unknown_record:replaced")),
        "{logs:?}"
    );
    assert_eq!(rig.text().as_deref(), Some("crowbar ALL=(ALL) NOPASSWD: ALL\n"));

    rig.refuse.store(false, Ordering::Relaxed);
    record.set(YoloMode::Off, UNTIL).unwrap();
    assert!(
        rig.logs()
            .iter()
            .any(|line| line.starts_with("op=yolo outcome=unknown_record:removed ")),
        "{:?}",
        rig.logs()
    );
}
