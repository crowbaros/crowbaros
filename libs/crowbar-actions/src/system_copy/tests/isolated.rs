use super::super::*;
use super::fixture::{Fixture, discard, fingerprint, put, scratch, set_mode};
use crate::error::ErrorKind;
use rustix::process::{Pid, Resource, Rlimit, Signal, kill_process, setrlimit};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread::sleep;

const INSIDE: &str = "SYSTEM_COPY_TEST_ALONE";
const TICKS: &str = "while :; do echo tick >> /etc/ticks; sleep 0.02; done";
const PLACES: [&str; 2] = ["etc/ticks", "cell/etc/ticks"];

const WITH_NO_FILE_LEFT_OPEN: &str = r#"
    for file in /proc/self/fd/*; do
        number=${file##*/}
        [ "$number" -le 2 ] || eval "exec $number>&-"
    done
    exec "$0" "$@"
"#;

fn busy() -> String {
    format!("setsid sh -c '{TICKS}' & setsid chroot /cell sh -c '{TICKS}' &")
}

static STAND_IN: OnceLock<PathBuf> = OnceLock::new();

fn this_test(name: &str) -> Vec<String> {
    let path = format!("system_copy::tests::{name}");
    ["--exact", &path, "--test-threads=1", "--nocapture"]
        .map(str::to_owned)
        .to_vec()
}

fn skip(why: &str) {
    assert!(std::env::var_os("CROWBAR_ISOLATION_TESTS").is_none(), "{why}");
    writeln!(std::io::stderr(), "SKIPPED system copy isolation: {why}").unwrap();
}

pub(super) fn alone(name: &str) -> bool {
    if std::env::var_os(INSIDE).is_some() {
        return true;
    }
    if !cfg!(target_arch = "x86_64") {
        skip("the system call filter is only for x86_64, so nothing runs in a copy here");
        return false;
    }
    let bwrap = isolation::bwrap()
        .args(["--unshare-user", "--ro-bind", "/", "/", "true"])
        .output();
    if !bwrap.is_ok_and(|ended| ended.status.success()) {
        skip("this system gives this account no user namespace through /usr/bin/bwrap");
        return false;
    }
    let ended = Command::new("bash")
        .args(["-c", WITH_NO_FILE_LEFT_OPEN])
        .arg(std::env::current_exe().unwrap())
        .args(this_test(name))
        .env(INSIDE, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ended.stdout).into_owned() + &String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success() && said.contains("1 passed"), "{said}");
    false
}

pub(super) fn command(id: &str, argv: &[&str]) -> SystemCopyRunArgs {
    SystemCopyRunArgs {
        id: id.into(),
        argv: argv.iter().map(|word| (*word).to_owned()).collect(),
        cwd: None,
        timeout_seconds: Some(20),
    }
}

pub(super) fn shell(id: &str, script: &str) -> SystemCopyRunArgs {
    command(id, &["sh", "-c", script])
}

pub(super) fn run(fixture: &Fixture, args: &SystemCopyRunArgs) -> Result<SystemCopyRan, ActionError> {
    fixture.copies.run(args, &|| false, &mut |_, _| ())
}

fn no_longer_ticks(root: &Path) {
    let read = || PLACES.map(|place| fs::read(root.join(place)).unwrap());
    let ticks = read();
    assert!(ticks.iter().all(|ticks| !ticks.is_empty()));
    sleep(Duration::from_millis(200));
    assert_eq!(read(), ticks);
}

#[test]
fn root_in_a_copy_changes_the_copy_and_never_the_system() {
    if !alone("isolated::root_in_a_copy_changes_the_copy_and_never_the_system") {
        return;
    }
    let fixture = Fixture::with_programs();
    let system = fingerprint(fixture.dir.path());
    let id = fixture.create();
    let script = "echo hello > /etc/motd; rm /etc/hosts; chmod 0755 /etc/conf.d/limits; mkdir /usr/share/new; \
                  echo said; echo wrong >&2; exit 7";
    let heard = RefCell::new(String::new());
    let ran = fixture
        .copies
        .run(&shell(&id, script), &|| false, &mut |_, text| {
            heard.borrow_mut().push_str(text);
        })
        .unwrap();
    assert_eq!(
        ran,
        SystemCopyRan {
            ending: SystemCopyEnding::Exited,
            exit_status: Some(7),
            stdout: "said\n".into(),
            stderr: "wrong\n".into(),
            stdout_left_out: 0,
            stderr_left_out: 0,
        }
    );
    assert!(heard.borrow().contains("said") && heard.borrow().contains("wrong"));
    let next = run(&fixture, &command(&id, &["cat", "/etc/motd"])).unwrap();
    assert_eq!((next.exit_status, next.stdout.as_str()), (Some(0), "hello\n"));
    assert_eq!(run(&fixture, &shell(&id, "kill -9 $$")).unwrap().exit_status, Some(137));
    let paths: Vec<_> = fixture
        .changes(&id)
        .changes
        .into_iter()
        .map(|change| change.path)
        .collect();
    assert_eq!(
        paths,
        ["/etc/conf.d/limits", "/etc/hosts", "/etc/motd", "/usr/share/new"]
    );
    discard(&fixture.copies, &id).unwrap();
    fs::remove_dir_all(&fixture.copies.store).unwrap();
    assert_eq!(fingerprint(fixture.dir.path()), system);
}

#[test]
fn a_command_in_a_copy_sees_no_socket_home_network_or_open_file_of_the_system() {
    if !alone("isolated::a_command_in_a_copy_sees_no_socket_home_network_or_open_file_of_the_system") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let script = "[ -k /tmp ] && echo sticky; for f in /home/* /run/* /root/* /tmp/* /proc/self/fd/*; do echo \"$f\"; done; \
                  cat /proc/net/dev /proc/self/cgroup; echo \"$HOME $USER ${SYSTEM_COPY_TEST_ALONE-none}\"; \
                  for f in /proc/1/fd/*; do f=${f##*/}; echo \"first $f\"; \
                  [ $f -le 2 ] || { cat /proc/1/fdinfo/$f; echo \"end $f\"; }; done";
    let seen = run(&fixture, &shell(&id, script)).unwrap().stdout;
    let (seen, first) = seen.split_at(seen.find("first ").unwrap());
    let others: Vec<_> = first.lines().filter(|line| line.starts_with("end ")).collect();
    for own in 0..=2 {
        assert!(first.lines().any(|line| line == format!("first {own}")), "{first}");
    }
    assert_eq!(
        (others.len(), first.matches("eventfd-count:").count()),
        (1, 1),
        "{first}"
    );
    for empty in ["sticky", "/home/*", "/run/*", "/root/*", "/tmp/*"] {
        assert!(seen.lines().any(|line| line == empty), "{seen}");
    }
    let open: Vec<_> = seen.lines().filter(|line| line.starts_with("/proc/self/fd/")).collect();
    assert!(
        open.iter()
            .all(|file| matches!(&file["/proc/self/fd/".len()..], "0" | "1" | "2" | "3")),
        "{seen}"
    );
    let links: Vec<_> = seen
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, _)| name.trim())
        .filter(|name| !name.is_empty() && !name.contains(' ') && *name != "0")
        .collect();
    assert_eq!(links, ["lo"], "{seen}");
    assert!(seen.contains("0::/\n") && seen.contains("/root root none"), "{seen}");
}

#[test]
fn root_of_a_copy_has_the_listed_capabilities_and_the_filter_and_gains_nothing() {
    if !alone("isolated::root_of_a_copy_has_the_listed_capabilities_and_the_filter_and_gains_nothing") {
        return;
    }
    const NUMBERS: [u32; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 18, 31];
    let listed: u64 = NUMBERS.iter().map(|number| 1_u64 << number).sum();
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    for (process, held) in [("1", 0), ("self", listed)] {
        let status = run(&fixture, &command(&id, &["cat", &format!("/proc/{process}/status")]))
            .unwrap()
            .stdout;
        let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name)).unwrap().trim();
        for (name, expected) in [
            ("CapInh:", held),
            ("CapPrm:", held),
            ("CapEff:", held),
            ("CapBnd:", listed),
            ("CapAmb:", held),
        ] {
            assert_eq!(u64::from_str_radix(field(name), 16), Ok(expected), "{process} {name}");
        }
        for (name, expected) in [("NoNewPrivs:", "1"), ("Seccomp:", "2")] {
            assert_eq!(field(name), expected, "{process} {name}");
        }
    }
}

fn with_a_slow_first_process() -> (Fixture, String) {
    let mut fixture = Fixture::with_programs();
    let stand_in = fixture.dir.path().join("bwrap");
    let script = "#!/bin/bash\nulimit -Sn \"$(ulimit -Hn)\"\nmost=$(ulimit -n)\n\
                  [ \"$most\" != unlimited ] && [ \"$most\" -lt 20100 ] || most=20100\n\
                  for ((i = 100; i < most; i++)); do exec {file}< /dev/null; done\n\
                  exec /usr/bin/bwrap \"$@\"\n";
    fs::write(&stand_in, script).unwrap();
    set_mode(&stand_in, 0o755);
    let id = fixture.create();
    STAND_IN.set(stand_in).unwrap();
    fixture.copies.bwrap = || Command::new(STAND_IN.get().unwrap());
    (fixture, id)
}

#[test]
fn a_command_starts_only_after_a_slow_first_process_gave_up_what_it_had() {
    if !alone("isolated::a_command_starts_only_after_a_slow_first_process_gave_up_what_it_had") {
        return;
    }
    let (fixture, id) = with_a_slow_first_process();
    let before = hold::filters(&fs::read_to_string("/proc/self/status").unwrap()).unwrap();
    for _ in 0..3 {
        let status = run(&fixture, &command(&id, &["cat", "/proc/1/status"])).unwrap().stdout;
        assert!(hold::settled(&status, before), "{status}");
    }
    let files = run(
        &fixture,
        &shell(&id, "for f in /proc/1/fd/*; do echo \"${f##*/}\"; done"),
    )
    .unwrap()
    .stdout;
    assert_eq!(files.lines().count(), 4, "{files}");
}

#[test]
fn a_command_held_when_bubblewrap_is_killed_ends_at_once_and_never_ran() {
    if !alone("isolated::a_command_held_when_bubblewrap_is_killed_ends_at_once_and_never_ran") {
        return;
    }
    let (fixture, id) = with_a_slow_first_process();
    let path = fixture.root_of(&id);
    let root = File::open(&path).unwrap();
    let argv = ["sh", "-c", "echo ran > /etc/motd"].map(str::to_owned);
    let mut isolated = isolation::Isolated::prepare(fixture.copies.bwrap, (&root, &path), "/", &argv).unwrap();
    let outer = Pid::from_child(&isolated.child);
    let killed = isolated
        .release(&|| {
            let _ = kill_process(outer, Signal::KILL);
            false
        })
        .unwrap_err();
    assert_eq!(killed.kind, ErrorKind::Unavailable, "{killed}");
    assert_eq!(isolating(&path), Vec::new());
    assert_eq!(fs::read(path.join("etc/motd")).unwrap(), b"welcome\n");
}

#[test]
fn a_command_waits_until_it_is_let_go() {
    if !alone("isolated::a_command_waits_until_it_is_let_go") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let path = fixture.root_of(&id);
    let root = File::open(&path).unwrap();
    let argv = ["sh", "-c", "echo ran > /etc/motd"].map(str::to_owned);
    let prepare = || isolation::Isolated::prepare(isolation::bwrap, (&root, &path), "/", &argv).unwrap();
    let mut stopped = prepare();
    stopped.release(&|| true).unwrap();
    sleep(Duration::from_millis(300));
    drop(stopped);
    assert_eq!(fs::read(path.join("etc/motd")).unwrap(), b"welcome\n");
    let mut isolated = prepare();
    let until = Instant::now() + Duration::from_secs(30);
    let hold = isolated.open_gate().unwrap().unwrap();
    while !hold.settled() {
        assert!(isolated.child.try_wait().unwrap().is_none() && Instant::now() < until);
        sleep(Duration::from_millis(1));
    }
    sleep(Duration::from_millis(300));
    assert_eq!(fs::read(path.join("etc/motd")).unwrap(), b"welcome\n");
    hold.let_go().unwrap();
    while isolated.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until);
        sleep(Duration::from_millis(1));
    }
    assert!(matches!(isolated.ended(), isolation::Ended::Exited(0)));
    assert_eq!(fs::read(path.join("etc/motd")).unwrap(), b"ran\n");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn a_held_pipe_is_full_with_what_one_read_takes_out() {
    let (from, to) = rustix::pipe::pipe().unwrap();
    let to = File::from(to);
    assert!(hold::fill(&to).is_some());
    assert_eq!(rustix::pipe::fcntl_getpipe_size(&to).unwrap(), 4096);
    assert_eq!(rustix::io::ioctl_fionread(&from).unwrap(), 4096);
    rustix::io::ioctl_fionbio(&to, true).unwrap();
    assert_eq!(rustix::io::write(&to, &[0]), Err(rustix::io::Errno::AGAIN));
}

#[test]
fn the_first_process_is_done_only_without_capabilities_and_with_the_filter() {
    let status = |inherited: &str, others: &str, filters: u64| {
        format!(
            "Name:\tbwrap\nCapInh:\t{inherited}\nCapPrm:\t{others}\nCapEff:\t{others}\n\
             CapBnd:\t00000000800401ff\nCapAmb:\t0000000000000000\nSeccomp:\t2\nSeccomp_filters:\t{filters}\n"
        )
    };
    const NONE: &str = "0000000000000000";
    const LISTED: &str = "00000000800401ff";
    for before in [0, 1] {
        assert!(hold::settled(&status(NONE, NONE, before + 1), before));
        for unfinished in [
            status(NONE, NONE, before),
            status(LISTED, LISTED, before),
            status(LISTED, NONE, before + 1),
            status(NONE, LISTED, before + 1),
            String::new(),
        ] {
            assert!(!hold::settled(&unfinished, before), "{unfinished}");
        }
    }
}

#[test]
fn a_command_does_not_wait_for_another_whose_isolation_is_slow() {
    if !alone("isolated::a_command_does_not_wait_for_another_whose_isolation_is_slow") {
        return;
    }
    let fixture = Fixture::with_programs();
    let (slow, quick) = (fixture.create(), fixture.create());
    let stand_in = fixture.dir.path().join("bwrap");
    let (started, over) = (fixture.dir.path().join("started"), fixture.dir.path().join("over"));
    let script = format!(
        "#!/bin/sh\n: > {}\nwhile [ ! -e {} ]; do sleep 0.02; done\n",
        started.display(),
        over.display()
    );
    fs::write(&stand_in, script).unwrap();
    set_mode(&stand_in, 0o755);
    STAND_IN.set(stand_in).unwrap();
    let stalled = SystemCopies {
        bwrap: || Command::new(STAND_IN.get().unwrap()),
        ..fixture.copies.clone()
    };
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| stalled.run(&command(&slow, &["true"]), &|| false, &mut |_, _| ()));
        while !started.exists() && !waiting.is_finished() {
            sleep(Duration::from_millis(5));
        }
        let ran = run(&fixture, &command(&quick, &["cat", "/etc/motd"]));
        let still_waiting = !waiting.is_finished();
        fs::write(&over, "").unwrap();
        assert_eq!(waiting.join().unwrap().unwrap_err().kind, ErrorKind::Unavailable);
        assert_eq!(ran.unwrap().stdout, "welcome\n");
        assert!(still_waiting);
    });
}

#[test]
fn no_process_of_a_command_leaves_a_core_and_none_can_change_that() {
    if !alone("isolated::no_process_of_a_command_leaves_a_core_and_none_can_change_that") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let limits = |args: &SystemCopyRunArgs| -> Vec<String> {
        let said = run(&fixture, args).unwrap().stdout;
        said.lines()
            .filter(|line| line.starts_with("Max core file size") || line.starts_with("moved"))
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    };
    const HELD: &str = "Max core file size 1 1 bytes";
    assert_eq!(limits(&command(&id, &["cat", "/proc/self/limits"])), [HELD]);
    let script = "cat /proc/1/limits /proc/$$/limits; setsid cat /proc/self/limits; chroot /cell cat < /proc/self/limits; \
                  for limit in '-S -c 0' '-S -c unlimited' '-H -c 0' '-H -c unlimited' '-c 0' '-c unlimited'; do \
                  (ulimit $limit 2> /dev/null && echo \"moved $limit\"; cat /proc/self/limits); done";
    assert_eq!(limits(&shell(&id, script)), [HELD; 10]);
}

#[test]
fn nothing_runs_when_a_crash_could_leave_a_core() {
    if !alone("isolated::nothing_runs_when_a_crash_could_leave_a_core") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let copy = fingerprint(&fixture.root_of(&id));
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    setrlimit(Resource::Core, none).unwrap();
    let refused = run(&fixture, &shell(&id, "echo ran > /etc/motd")).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Unavailable, "{refused}");
    assert!(refused.message.contains("Isolation is unavailable"), "{refused}");
    assert_eq!(fingerprint(&fixture.root_of(&id)), copy);
    assert_eq!(isolating(&fixture.root_of(&id)), Vec::new());
}

#[test]
fn stop_and_the_deadline_end_every_process_even_in_a_session_of_its_own() {
    if !alone("isolated::stop_and_the_deadline_end_every_process_even_in_a_session_of_its_own") {
        return;
    }
    let fixture = Fixture::with_programs();
    let system = fingerprint(fixture.system());
    let id = fixture.create();
    let busy = format!(
        "{} while [ ! -s /etc/ticks ] || [ ! -s /cell/etc/ticks ]; do sleep 0.02; done; echo ready; sleep 60",
        busy()
    );
    let started = Cell::new(false);
    let stopped = fixture
        .copies
        .run(&shell(&id, &busy), &|| started.get(), &mut |_, text| {
            started.set(started.get() || text.contains("ready"));
            assert_eq!(discard(&fixture.copies, &id).unwrap_err().kind, ErrorKind::Conflict);
            assert!(fixture.copies.list().unwrap().copies[0].in_use);
        })
        .unwrap_err();
    assert_eq!(stopped.kind, ErrorKind::Unavailable);
    assert!(stopped.message.contains("stopped"), "{stopped}");
    no_longer_ticks(&fixture.root_of(&id));

    let late = SystemCopyRunArgs {
        timeout_seconds: Some(2),
        ..shell(&id, &busy)
    };
    let late = run(&fixture, &late).unwrap();
    assert_eq!((late.ending, late.exit_status), (SystemCopyEnding::TimedOut, None));
    assert_eq!(late.stdout, "ready\n");
    no_longer_ticks(&fixture.root_of(&id));

    let left_behind = format!("setsid sh -c '{TICKS}' > /dev/null 2>&1 & sleep 0.2");
    assert_eq!(run(&fixture, &shell(&id, &left_behind)).unwrap().exit_status, Some(0));
    no_longer_ticks(&fixture.root_of(&id));
    discard(&fixture.copies, &id).unwrap();
    assert_eq!(fixture.left_in_store(), Vec::<String>::new());
    assert_eq!(fingerprint(fixture.system()), system);
}

#[test]
fn a_command_ends_when_what_ran_it_is_killed() {
    const NAME: &str = "isolated::a_command_ends_when_what_ran_it_is_killed";
    const SETTLED: u64 = 1000;
    const STORE: &str = "SYSTEM_COPY_TEST_STORE";
    if let Some(store) = std::env::var_os(STORE) {
        let copies = SystemCopies {
            system: "/nonexistent".into(),
            store: store.into(),
            bwrap: isolation::bwrap,
            share: |_, _| Ok(()),
            caller: Caller::Person,
        };
        let id = copies.list().unwrap().copies[0].id.clone();
        let _ = copies.run(&shell(&id, &format!("{} sleep 60", busy())), &|| false, &mut |_, _| ());
        return;
    }
    if !alone(NAME) {
        return;
    }
    let fixture = Fixture::with_programs();
    let system = fingerprint(fixture.system());
    let id = fixture.create();
    let root = fixture.root_of(&id);
    let ticks = PLACES.map(|place| root.join(place));
    for milliseconds in [0, 5, 10, 15, 20, 30, 40, 80, SETTLED] {
        for ticks in &ticks {
            let _ = fs::remove_file(ticks);
        }
        let mut runner = Command::new(std::env::current_exe().unwrap())
            .args(this_test(NAME))
            .env(STORE, &fixture.copies.store)
            .process_group(0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        if milliseconds == SETTLED {
            let until = Instant::now() + Duration::from_secs(30);
            let ticking = |place: &PathBuf| fs::metadata(place).is_ok_and(|file| file.len() > 0);
            while Instant::now() < until && !ticks.iter().all(ticking) {
                sleep(Duration::from_millis(5));
            }
        } else {
            sleep(Duration::from_millis(milliseconds));
        }
        runner.kill().unwrap();
        runner.wait().unwrap();
        sleep(Duration::from_millis(100));
        if milliseconds < SETTLED {
            fixture.changes(&id);
            assert_eq!(isolating(&root), Vec::new(), "killed after {milliseconds} ms");
        }
        let read = || ticks.each_ref().map(|ticks| fs::read(ticks).unwrap_or_default());
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let seen = read();
            sleep(Duration::from_millis(200));
            if read() == seen {
                break;
            }
            assert!(Instant::now() < until, "still runs, killed after {milliseconds} ms");
        }
    }
    assert!(ticks.iter().all(|ticks| ticks.exists()));
    fixture.changes(&id);
    discard(&fixture.copies, &id).unwrap();
    assert_eq!(fingerprint(fixture.system()), system);
}

fn isolating(root: &Path) -> Vec<Pid> {
    let names = |process: &Path| {
        let read = |name: &str| fs::read(process.join(name)).unwrap_or_default();
        read("comm") == b"bwrap\n"
            && read("cmdline")
                .split(|byte| *byte == 0)
                .any(|word| word == root.as_os_str().as_bytes())
    };
    fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|entry| names(&entry.path()))
        .filter_map(|entry| Pid::from_raw(entry.file_name().to_str()?.parse().ok()?))
        .collect()
}

#[test]
fn a_process_that_waits_for_a_killed_bubblewrap_is_ended_by_the_next_action() {
    if !alone("isolated::a_process_that_waits_for_a_killed_bubblewrap_is_ended_by_the_next_action") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    let mut outer = isolation::bwrap()
        .args(["--die-with-parent", "--unshare-user", "--unshare-pid", "--info-fd", "1"])
        .args(["--userns-block-fd", "0", "--bind"])
        .arg(&root)
        .args(["/", "true"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    while isolating(&root).len() < 2 {
        assert!(outer.try_wait().unwrap().is_none());
        sleep(Duration::from_millis(5));
    }
    outer.kill().unwrap();
    outer.wait().unwrap();
    assert_eq!(isolating(&root).len(), 1);
    fixture.changes(&id);
    assert_eq!(isolating(&root), Vec::new());
}

#[test]
fn a_command_whose_bubblewrap_was_killed_is_never_said_not_to_have_run() {
    if !alone("isolated::a_command_whose_bubblewrap_was_killed_is_never_said_not_to_have_run") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    let own = std::process::id().to_string();
    let killed = fixture
        .copies
        .run(
            &shell(&id, "echo ran > /etc/motd; echo ready; sleep 60"),
            &|| false,
            &mut |_, _| {
                for process in isolating(&root) {
                    let status =
                        fs::read_to_string(format!("/proc/{}/status", process.as_raw_nonzero())).unwrap_or_default();
                    if status
                        .lines()
                        .any(|line| line.strip_prefix("PPid:").is_some_and(|parent| parent.trim() == own))
                    {
                        kill_process(process, Signal::KILL).unwrap();
                    }
                }
            },
        )
        .unwrap_err();
    assert_eq!(killed.kind, ErrorKind::IoError, "{killed}");
    assert!(killed.message.contains("may have run"), "{killed}");
    assert_eq!(fs::read(root.join("etc/motd")).unwrap(), b"ran\n");
    assert_eq!(
        run(&fixture, &command(&id, &["cat", "/etc/motd"])).unwrap().stdout,
        "ran\n"
    );
}

#[test]
fn what_bubblewrap_says_before_the_process_it_started_is_passed_over() {
    if !alone("isolated::what_bubblewrap_says_before_the_process_it_started_is_passed_over") {
        return;
    }
    let mut fixture = Fixture::with_programs();
    let stand_in = fixture.dir.path().join("bwrap");
    let script = "#!/bin/bash\nwords=(\"$@\")\nwhile [ \"$1\" != --json-status-fd ]; do shift; done\n\
                  echo '{ \"other\": 1 }' >&\"$2\"\nexec /usr/bin/bwrap \"${words[@]}\"\n";
    fs::write(&stand_in, script).unwrap();
    set_mode(&stand_in, 0o755);
    let id = fixture.create();
    STAND_IN.set(stand_in).unwrap();
    fixture.copies.bwrap = || Command::new(STAND_IN.get().unwrap());
    assert_eq!(
        run(&fixture, &command(&id, &["cat", "/etc/motd"])).unwrap().stdout,
        "welcome\n"
    );
}

#[test]
fn a_leftover_that_cannot_be_removed_stops_nobody_and_is_shown_with_its_cause() {
    const NAME: &str = "isolated::a_leftover_that_cannot_be_removed_stops_nobody_and_is_shown_with_its_cause";
    const MOUNTS: &str = "SYSTEM_COPY_TEST_MOUNTS";
    if std::env::var_os(MOUNTS).is_none() {
        if !alone(NAME) {
            return;
        }
        let ended = Command::new("unshare")
            .args(["--user", "--map-root-user", "--mount"])
            .arg(std::env::current_exe().unwrap())
            .args(this_test(NAME))
            .env(MOUNTS, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stdout).into_owned() + &String::from_utf8_lossy(&ended.stderr);
        assert!(ended.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let fixture = Fixture::new();
    let one = fixture.thread("t-one");
    let id = one.create(&|| false).unwrap().id;
    let gone = fixture.copies.store.join(format!("{id}.gone"));
    fs::rename(fixture.copies.store.join(&id), &gone).unwrap();
    let stuck = gone.join(ROOT).join("usr");
    let mount = |program: &str, words: &[&str]| {
        assert!(
            Command::new(program)
                .args(words)
                .arg(&stuck)
                .status()
                .unwrap()
                .success()
        );
    };
    mount("mount", &["-t", "tmpfs", "none"]);
    for (copies, shown) in [(&fixture.copies, 1), (&one, 1), (&fixture.thread("t-other"), 0)] {
        let made = copies.create(&|| false).unwrap().id;
        discard(copies, &made).unwrap();
        assert_eq!(copies.list().unwrap().unfinished, vec![id.clone(); shown]);
    }
    let cause = discard(&fixture.copies, &id).unwrap_err();
    assert_eq!(cause.kind, ErrorKind::IoError);
    assert!(cause.message.contains(gone.to_str().unwrap()), "{cause}");
    mount("umount", &[]);
    discard(&fixture.copies, &id).unwrap();
    assert_eq!(fixture.left_in_store(), Vec::<String>::new());
}

#[test]
fn a_command_that_cannot_start_is_told_apart_from_isolation_that_is_missing() {
    if !alone("isolated::a_command_that_cannot_start_is_told_apart_from_isolation_that_is_missing") {
        return;
    }
    let mut fixture = Fixture::with_programs();
    let id = fixture.create();
    let copy = fingerprint(&fixture.root_of(&id));
    let absent = run(&fixture, &command(&id, &["no-such-program"])).unwrap_err();
    assert_eq!(absent.kind, ErrorKind::InvalidInput, "{absent}");
    assert!(absent.message.contains("nothing ran"), "{absent}");
    let nowhere = SystemCopyRunArgs {
        cwd: Some("/no/such/folder".into()),
        ..shell(&id, "echo ran > /etc/motd")
    };
    assert_eq!(run(&fixture, &nowhere).unwrap_err().kind, ErrorKind::InvalidInput);
    fixture.copies.bwrap = || Command::new("/no/such/bwrap");
    let missing = run(&fixture, &shell(&id, "echo ran > /etc/motd")).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::Unavailable, "{missing}");
    assert!(missing.message.contains("Isolation is unavailable"), "{missing}");
    assert_eq!(fingerprint(&fixture.root_of(&id)), copy);
}

#[test]
fn nothing_runs_when_bubblewrap_goes_on_without_isolating() {
    if !alone("isolated::nothing_runs_when_bubblewrap_goes_on_without_isolating") {
        return;
    }
    let mut fixture = Fixture::with_programs();
    let stand_in = fixture.dir.path().join("bwrap");
    let ran = fixture.dir.path().join("ran");
    let script = format!(
        "#!/bin/bash\nwhile [ $# -gt 0 ]; do case $1 in --json-status-fd) status=$2;; --seccomp) gate=$2;; esac; shift; done\n\
         echo \"{{ \\\"child-pid\\\": $$ }}\" >&\"$status\"\n\
         [ \"$(wc -c <&\"$gate\")\" = {} ] && echo ran > {}\n",
        filter::program().unwrap().len(),
        ran.display()
    );
    fs::write(&stand_in, script).unwrap();
    set_mode(&stand_in, 0o755);
    let id = fixture.create();
    STAND_IN.set(stand_in).unwrap();
    fixture.copies.bwrap = || Command::new(STAND_IN.get().unwrap());
    let mut args = command(&id, &["true"]);
    args.timeout_seconds = Some(2);
    let refused = run(&fixture, &args).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Unavailable, "{refused}");
    sleep(Duration::from_millis(100));
    assert!(!ran.exists());
}

#[test]
fn nothing_runs_where_there_are_no_user_namespaces() {
    const NAME: &str = "isolated::nothing_runs_where_there_are_no_user_namespaces";
    const STORE: &str = "SYSTEM_COPY_TEST_STORE";
    if let Some(store) = std::env::var_os(STORE) {
        let copies = SystemCopies {
            system: "/nonexistent".into(),
            store: store.into(),
            bwrap: isolation::bwrap,
            share: |_, _| Ok(()),
            caller: Caller::Person,
        };
        let id = copies.list().unwrap().copies[0].id.clone();
        let refused = copies
            .run(&shell(&id, "echo ran > /etc/motd"), &|| false, &mut |_, _| ())
            .unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Unavailable, "{refused}");
        assert!(refused.message.contains("did not run anywhere"), "{refused}");
        return;
    }
    if !alone(NAME) {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let copy = fingerprint(&fixture.root_of(&id));
    let system = fingerprint(fixture.system());
    let ended = Command::new("unshare")
        .args(["--user", "--map-root-user", "sh", "-c"])
        .arg("echo 0 > /proc/sys/user/max_user_namespaces && exec \"$@\"")
        .arg("sh")
        .arg(std::env::current_exe().unwrap())
        .args(this_test(NAME))
        .env(STORE, &fixture.copies.store)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ended.stdout).into_owned() + &String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success() && said.contains("1 passed"), "{said}");
    assert_eq!(fingerprint(&fixture.root_of(&id)), copy);
    assert_eq!(fingerprint(fixture.system()), system);
}

#[test]
fn a_command_is_refused_a_file_this_program_was_left_open() {
    if !alone("isolated::a_command_is_refused_a_file_this_program_was_left_open") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let home = scratch();
    put(home.path(), "letter", "private");
    let folder = File::open(home.path()).unwrap();
    rustix::io::fcntl_setfd(&folder, rustix::io::FdFlags::empty()).unwrap();
    let refused = run(&fixture, &command(&id, &["cat", "/etc/motd"])).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Unavailable, "{refused}");
    drop(folder);
    assert_eq!(
        run(&fixture, &command(&id, &["cat", "/etc/motd"])).unwrap().exit_status,
        Some(0)
    );
}

#[test]
fn what_a_command_writes_is_kept_to_its_end_and_counted() {
    if !alone("isolated::what_a_command_writes_is_kept_to_its_end_and_counted") {
        return;
    }
    let fixture = Fixture::with_programs();
    let id = fixture.create();
    let script = "i=0; while [ $i -lt 30000 ]; do echo \"line é $i\"; i=$((i+1)); done; printf 'end'";
    let ran = run(&fixture, &shell(&id, script)).unwrap();
    let whole: String = (0..30000).map(|i| format!("line é {i}\n")).collect::<String>() + "end";
    assert!(whole.ends_with(&ran.stdout), "{}", &ran.stdout[..80]);
    assert_eq!(ran.stdout.len() as u64 + ran.stdout_left_out, whole.len() as u64);
    assert!(ran.stdout.len() > 60 << 10);
    let bytes = "i=0; while [ $i -lt 20000 ]; do printf '\\001\\002\\377\\033'; i=$((i+1)); done";
    let ran = run(&fixture, &shell(&id, bytes)).unwrap();
    assert!(serde_json::to_string_pretty(&ran).unwrap().len() < 128 << 10);
}
