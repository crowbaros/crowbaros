use super::*;
use rustix::process::kill_process_group;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const ROLE: &str = "JOB_STAND_IN_ROLE";
const FOLDER_OF: &str = "JOB_STAND_IN_FOLDER";
const PATIENCE: Duration = Duration::from_secs(20);

#[track_caller]
fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let until = Instant::now() + PATIENCE;
    while !ready() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn new_job() -> NewJob {
    NewJob {
        request: JobRequest::UpdateEverything {
            without_snapshot: false,
        },
        title: "Update everything".into(),
        steps: vec![StepName::Look, StepName::Ask, StepName::Download, StepName::System],
        update: Some(UpdateNotes::default()),
    }
}

fn begun(jobs: &Jobs) -> Writer<Value> {
    jobs.hold().unwrap().begin(JobKind::Update, new_job()).unwrap()
}

fn state(jobs: &Jobs) -> JobState {
    jobs.read::<Value>(JobKind::Update)
        .unwrap()
        .map_or(JobState::None, |(_, state)| state)
}

fn stand_in(role: &str, folder: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "job::tests::a_process_that_takes_a_role", "--nocapture"])
        .env(ROLE, role)
        .env(FOLDER_OF, folder);
    command
}

fn start_stand_in(folder: &Path, tie: Tie) -> Result<Started, ActionError> {
    start::start_as(stand_in("job", folder), None, tie)
}

#[test]
fn a_process_that_takes_a_role() {
    let (Ok(role), Some(folder)) = (std::env::var(ROLE), std::env::var_os(FOLDER_OF)) else {
        return;
    };
    let folder = PathBuf::from(folder);
    let jobs = Jobs::at(folder.join("jobs"));
    match role.as_str() {
        "job" => {
            let tether = Tether::of_this_process().unwrap();
            let held = match jobs.hold() {
                Ok(held) => held,
                Err(error) => return tether.refused(&error),
            };
            let writer = Arc::new(held.begin::<Value>(JobKind::Update, new_job()).unwrap());
            writer.begin_step(StepName::Ask);
            tether.begun(&writer);
            wait_until("the yes", || folder.join("yes").exists());
            writer.change(|job| {
                job.can_stop = false;
                job.steps[1].state = StepState::Done;
            });
            tether.running();
            wait_until("the end", || folder.join("end").exists());
            writer.change(|job| job.result = Some(json!("done")));
        }
        "free" => {
            start_stand_in(&folder, Tie::Free).unwrap();
            std::thread::sleep(PATIENCE);
        }
        "tied" => {
            start_stand_in(&folder, Tie::UntilYes(PATIENCE)).unwrap();
            std::thread::sleep(PATIENCE);
        }
        "full-disk" => keep_a_result_on_a_full_disk(&jobs),
        other => panic!("no such role: {other}"),
    }
}

fn starter(role: &str, folder: &Path) -> Child {
    stand_in(role, folder)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn kill_group(starter: &mut Child) {
    kill_process_group(Pid::from_child(starter), Signal::KILL).unwrap();
    starter.wait().unwrap();
}

struct Machine {
    dir: TempDir,
    jobs: Jobs,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::at(dir.path().join("jobs"));
        Self { dir, jobs }
    }

    fn sign(&self, name: &str) {
        fs::write(self.dir.path().join(name), "").unwrap();
    }

    fn begin(&self, kind: JobKind) -> Writer<Value> {
        self.jobs.hold().unwrap().begin(kind, new_job()).unwrap()
    }

    fn one_that_is_done(&self, kind: JobKind) -> String {
        let writer = self.begin(kind);
        writer.change(|job| job.result = Some(json!("done")));
        writer.id()
    }

    fn is_seen(&self, kind: JobKind) -> bool {
        self.jobs.read::<Value>(kind).unwrap().unwrap().0.seen
    }

    fn wait_for(&self, wanted: JobState) {
        wait_until(&format!("{wanted:?}"), || state(&self.jobs) == wanted);
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.sign("yes");
        self.sign("end");
    }
}

#[test]
fn a_free_job_outlives_the_group_that_started_it_and_keeps_its_ask() {
    let machine = Machine::new();
    let mut starter = starter("free", machine.dir.path());
    machine.wait_for(JobState::Asking);
    let (job, _) = machine.jobs.read::<Value>(JobKind::Update).unwrap().unwrap();
    wait_until("the starter to let go", || starts_nothing_more(&job.id, &starter));
    kill_group(&mut starter);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(state(&machine.jobs), JobState::Asking);
    machine.sign("yes");
    machine.wait_for(JobState::Running);
    machine.sign("end");
    machine.wait_for(JobState::Finished);
}

fn starts_nothing_more(id: &str, starter: &Child) -> bool {
    let pid = id.rsplit_once('-').unwrap().1;
    let pipes = |pid: &str| -> Vec<PathBuf> {
        fs::read_dir(format!("/proc/{pid}/fd"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|fd| fs::read_link(fd.path()).ok())
            .collect()
    };
    let Ok(input) = fs::read_link(format!("/proc/{pid}/fd/0")) else {
        return false;
    };
    !pipes(&starter.id().to_string()).contains(&input)
}

#[test]
fn a_tied_job_goes_with_its_starter_before_the_yes_and_not_after() {
    let machine = Machine::new();
    let mut first = starter("tied", machine.dir.path());
    machine.wait_for(JobState::Asking);
    kill_group(&mut first);
    machine.wait_for(JobState::Cancelled);

    let mut second = starter("tied", machine.dir.path());
    machine.wait_for(JobState::Asking);
    machine.sign("yes");
    machine.wait_for(JobState::Running);
    kill_group(&mut second);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(state(&machine.jobs), JobState::Running);
    machine.sign("end");
    machine.wait_for(JobState::Finished);
}

#[test]
fn an_ask_nobody_answers_is_taken_back() {
    let machine = Machine::new();
    let started = start_stand_in(machine.dir.path(), Tie::UntilYes(Duration::from_secs(1))).unwrap();
    machine.wait_for(JobState::Cancelled);
    let (job, _) = machine.jobs.read::<Value>(JobKind::Update).unwrap().unwrap();
    assert_eq!(started, Started::TakenBack(job.id));
}

#[test]
fn a_job_that_runs_is_told_of_and_a_second_start_hears_of_it() {
    let machine = Machine::new();
    machine.sign("yes");
    let Started::Alone(id) = start_stand_in(machine.dir.path(), Tie::UntilYes(PATIENCE)).unwrap() else {
        panic!("the job did not run");
    };
    assert_eq!(machine.jobs.read::<Value>(JobKind::Update).unwrap().unwrap().0.id, id);
    let refused = start_stand_in(machine.dir.path(), Tie::Free).unwrap_err();
    assert_eq!(
        refused,
        ActionError::conflict("Another update is running. Follow it with crowbar software progress.")
    );
}

#[test]
fn a_program_that_is_no_job_could_not_start() {
    let refused = start::start_as(Command::new("/usr/bin/true"), None, Tie::Free).unwrap_err();
    assert_eq!(refused.kind, crate::ErrorKind::Unavailable);
}

#[test]
fn cancel_ends_a_job_before_the_yes_and_is_refused_after() {
    let machine = Machine::new();
    let Started::Alone(id) = start_stand_in(machine.dir.path(), Tie::Free).unwrap() else {
        panic!("the job did not begin");
    };
    machine.jobs.cancel("1766700000-1").unwrap_err();
    assert_eq!(state(&machine.jobs), JobState::Asking);
    machine.jobs.cancel(&id).unwrap();
    machine.wait_for(JobState::Cancelled);

    machine.sign("yes");
    let Started::Alone(id) = start_stand_in(machine.dir.path(), Tie::UntilYes(PATIENCE)).unwrap() else {
        panic!("the job did not run");
    };
    assert_eq!(
        machine.jobs.cancel(&id).unwrap_err().message,
        "It cannot be stopped any more."
    );
    assert_eq!(state(&machine.jobs), JobState::Running);
}

#[test]
fn cancel_signals_no_process_when_no_job_holds_the_lock() {
    let machine = Machine::new();
    let mut other = Command::new("/usr/bin/sleep").arg("60").spawn().unwrap();
    let writer = begun(&machine.jobs);
    let id = format!("1766700000-{}", other.id());
    writer.change(|job| job.id.clone_from(&id));
    drop(writer);
    machine.wait_for(JobState::Cancelled);
    machine.jobs.cancel(&id).unwrap_err();
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
}

#[test]
fn a_job_cut_short_is_told_from_one_that_had_changed_nothing() {
    let machine = Machine::new();
    assert_eq!(state(&machine.jobs), JobState::None);
    let writer = begun(&machine.jobs);
    writer.begin_step(StepName::Look);
    assert_eq!(state(&machine.jobs), JobState::Looking);
    drop(writer);
    machine.wait_for(JobState::Cancelled);

    let writer = begun(&machine.jobs);
    writer.change(|job| {
        job.can_stop = false;
        job.update.as_mut().unwrap().snapshot = Some("update-20261225-150500".into());
    });
    assert_eq!(state(&machine.jobs), JobState::Running);
    drop(writer);
    machine.wait_for(JobState::Interrupted);
    let (job, state) = machine.jobs.read::<Value>(JobKind::Update).unwrap().unwrap();
    assert_eq!(state, JobState::Interrupted);
    assert_eq!(job.update.unwrap().snapshot.as_deref(), Some("update-20261225-150500"));
}

#[test]
fn a_job_cut_short_stays_so_while_the_next_one_takes_its_place() {
    let machine = Machine::new();
    begun(&machine.jobs).change(|job| job.can_stop = false);
    let next = machine.jobs.hold().unwrap();
    assert_eq!(state(&machine.jobs), JobState::Interrupted);
    let _writer = next.begin::<Value>(JobKind::Update, new_job()).unwrap();
    assert_eq!(state(&machine.jobs), JobState::Looking);
}

#[test]
fn a_job_that_lives_is_never_read_as_over_while_one_follows_another() {
    let machine = Machine::new();
    drop(begun(&machine.jobs));
    let (first, _) = machine.jobs.read::<Value>(JobKind::Update).unwrap().unwrap();
    let over = Arc::new(Mutex::new(HashSet::from([first.id.clone()])));
    let reading = Arc::new(AtomicBool::new(true));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (jobs, over, reading) = (machine.jobs.clone(), Arc::clone(&over), Arc::clone(&reading));
            std::thread::spawn(move || {
                while reading.load(Ordering::Relaxed) {
                    let (job, state) = jobs.read::<Value>(JobKind::Update).unwrap().unwrap();
                    let is_over = over.lock().unwrap().contains(&job.id);
                    assert!(is_over || state == JobState::Looking, "{} reads {state:?}", job.id);
                }
            })
        })
        .collect();
    for n in 0..400 {
        let held = machine.jobs.hold().unwrap();
        let mut job = first.clone();
        job.id = format!("1766700000-{n}");
        File::options()
            .write(true)
            .open(machine.jobs.path(LOCK))
            .and_then(|mut lock| lock.write_all(job.id.as_bytes()))
            .unwrap();
        held.write(JobKind::Update, &job).unwrap();
        over.lock().unwrap().insert(job.id);
        drop(held);
    }
    reading.store(false, Ordering::Relaxed);
    for reader in readers {
        reader.join().unwrap();
    }
}

#[test]
fn a_cancel_that_crosses_the_yes_says_what_had_begun() {
    let machine = Machine::new();
    let end = |change: &dyn Fn(&mut Job<Value>)| {
        let writer = begun(&machine.jobs);
        writer.change(change);
        let id = writer.id();
        drop(writer);
        machine.jobs.was_called_off(&id)
    };
    end(&|_| ()).unwrap();
    let begun = "It had already begun. The step under way is still finished, and nothing after it.";
    assert_eq!(end(&|job| job.can_stop = false), Err(ActionError::conflict(begun)));
    let with_a_snapshot = end(&|job| {
        job.can_stop = false;
        job.update.as_mut().unwrap().snapshot = Some("update-20261225-150500".into());
    });
    assert_eq!(
        with_a_snapshot,
        Err(ActionError::conflict(format!(
            "{begun} Its snapshot is update-20261225-150500."
        )))
    );
    let over = end(&|job| {
        job.can_stop = false;
        job.result = Some(json!("done"));
    });
    assert_eq!(
        over,
        Err(ActionError::conflict("It was over before it could be stopped."))
    );
    machine.jobs.was_called_off("1766700000-1").unwrap();
}

#[test]
fn an_app_under_way_is_named_after_an_update_that_was_cut_short() {
    let machine = Machine::new();
    begun(&machine.jobs).change(|job| job.id = "1766700000-1".into());
    let _running = machine
        .jobs
        .hold()
        .unwrap()
        .begin::<AppResult>(
            JobKind::App,
            NewJob {
                title: "Google Chrome".into(),
                request: JobRequest::Update {
                    name: "google-chrome".into(),
                },
                ..new_job()
            },
        )
        .unwrap();
    assert_eq!(
        machine.jobs.hold_for(Duration::ZERO).err(),
        Some(ActionError::conflict(
            "Google Chrome is being updated. Try again when it is done."
        ))
    );
}

fn fifo(path: &Path) {
    use rustix::fs::{CWD, FileType, Mode, mknodat};
    mknodat(CWD, path, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
}

fn soon<T: Send + 'static>(what: &str, does: impl FnOnce() -> T + Send + 'static) -> T {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(does()));
    told.recv_timeout(PATIENCE).unwrap_or_else(|_| panic!("{what} hangs"))
}

#[test]
fn an_odd_lock_is_named_with_what_to_do_and_nothing_behind_it_is_touched() {
    let machine = Machine::new();
    drop(begun(&machine.jobs));
    let lock = machine.jobs.path(LOCK);
    assert_eq!(fs::metadata(&lock).unwrap().mode() & 0o777, 0o600);
    let own = machine.dir.path().join("own");
    fs::write(&own, "the person's own").unwrap();
    let link = |path: &Path| symlink(&own, path).unwrap();
    let folder = |path: &Path| fs::create_dir(path).unwrap();
    for (n, odd) in [&link as &dyn Fn(&Path), &fifo, &folder].into_iter().enumerate() {
        fs::rename(&lock, machine.dir.path().join(format!("aside-{n}"))).unwrap();
        odd(&lock);
        let jobs = machine.jobs.clone();
        let (held, read) = soon("an odd lock", move || {
            (
                jobs.hold().err().unwrap(),
                jobs.read::<Value>(JobKind::Update).unwrap_err(),
            )
        });
        assert_eq!(held, read);
        let said = format!("{} is in the way", lock.display());
        assert!(held.message.starts_with(&said), "{held}");
        assert!(held.message.contains("Move it elsewhere, then try again."));
    }
    assert_eq!(fs::read_to_string(&own).unwrap(), "the person's own");
    fs::rename(&lock, machine.dir.path().join("aside")).unwrap();
    drop(begun(&machine.jobs));
}

#[test]
fn an_odd_file_in_a_jobs_place_counts_as_none_and_the_next_job_takes_it() {
    let machine = Machine::new();
    drop(begun(&machine.jobs));
    let endless = |path: &Path| symlink("/dev/zero", path).unwrap();
    let huge = |path: &Path| File::create(path).unwrap().set_len(1 << 40).unwrap();
    for (n, odd) in [&fifo as &dyn Fn(&Path), &endless, &huge].into_iter().enumerate() {
        for name in ["update.json", "update.log"] {
            fs::rename(machine.jobs.path(name), machine.dir.path().join(format!("{name}-{n}"))).unwrap();
            odd(&machine.jobs.path(name));
        }
        let jobs = machine.jobs.clone();
        let (read, log) = soon("an odd file", move || {
            (jobs.read::<Value>(JobKind::Update).unwrap(), jobs.log(JobKind::Update))
        });
        assert!(read.is_none());
        assert!(log.len() as u64 <= LONGEST_FILE);
        begun(&machine.jobs).log("new");
        machine.wait_for(JobState::Cancelled);
        assert_eq!(machine.jobs.log(JobKind::Update), "new");
    }
}

fn put_a_folder_in_the_way(jobs: &Jobs, aside: &Path) {
    let file = jobs.path("update.json");
    fs::rename(&file, aside).unwrap();
    fs::create_dir(&file).unwrap();
}

#[test]
fn a_result_that_cannot_be_written_stays_in_memory_and_the_log_says_so() {
    let machine = Machine::new();
    let writer = begun(&machine.jobs);
    writer.log("raw output\n");
    put_a_folder_in_the_way(&machine.jobs, &machine.dir.path().join("aside"));
    writer.keep(|job| job.result = Some(json!("done")));
    assert_eq!(writer.job().result, Some(json!("done")));
    let log = machine.jobs.log(JobKind::Update);
    assert!(log.starts_with("How this went could not be kept."), "{log}");
    assert!(log.contains("update.json is in the way"), "{log}");
    drop(writer);
    let refused = machine
        .jobs
        .hold()
        .unwrap()
        .begin::<Value>(JobKind::Update, new_job())
        .err();
    assert!(refused.unwrap().message.contains("Move it elsewhere"));
}

const SMALL_DISK: &str = "65536";

fn keep_a_result_on_a_full_disk(jobs: &Jobs) {
    let writer = begun(jobs);
    writer.log(&"raw output\n".repeat(1000));
    let mut filler = File::create(jobs.folder().join("filler")).unwrap();
    while filler.write_all(&[0; 512]).is_ok() {}
    writer.change(|job| job.title = "Not kept".into());
    let title = |jobs: &Jobs| jobs.read::<Value>(JobKind::Update).unwrap().unwrap().0.title;
    assert_eq!(title(jobs), "Update everything");
    writer.keep(|job| job.update.as_mut().unwrap().snapshot = Some("update-20261225-150500".into()));
    let (job, _) = jobs.read::<Value>(JobKind::Update).unwrap().unwrap();
    assert_eq!(job.update.unwrap().snapshot.as_deref(), Some("update-20261225-150500"));
    let log = jobs.log(JobKind::Update);
    assert!(log.starts_with("The output up to here was left out"), "{log}");
}

#[test]
fn a_full_disk_costs_the_log_and_not_the_snapshot_or_the_result() {
    let machine = Machine::new();
    let bwrap = |command: &mut Command| {
        let ended = command.output();
        ended.map_or((false, String::new()), |ended| {
            (
                ended.status.success(),
                String::from_utf8_lossy(&ended.stdout).into_owned(),
            )
        })
    };
    let small_disk = |command: &mut Command| {
        command
            .args([
                "--unshare-user",
                "--dev-bind",
                "/",
                "/",
                "--size",
                SMALL_DISK,
                "--tmpfs",
            ])
            .arg(machine.dir.path());
    };
    let mut probe = Command::new("bwrap");
    small_disk(&mut probe);
    if !bwrap(probe.arg("true")).0 {
        let why = "bwrap cannot start a user and mount namespace for this account";
        assert!(std::env::var_os("CROWBAR_ISOLATION_TESTS").is_none(), "{why}");
        writeln!(std::io::stderr(), "SKIPPED full disk: {why}").unwrap();
        return;
    }
    let role = stand_in("full-disk", machine.dir.path());
    let mut command = Command::new("bwrap");
    small_disk(&mut command);
    command
        .arg(role.get_program())
        .args(role.get_args())
        .envs(role.get_envs().filter_map(|(name, value)| Some((name, value?))));
    let (went, said) = bwrap(&mut command);
    assert!(went && said.contains("1 passed"), "{said}");
}

#[test]
fn a_file_that_cannot_be_read_as_a_job_counts_as_none() {
    let machine = Machine::new();
    drop(begun(&machine.jobs));
    for text in ["", "{", "{\"state\":\"running\"}"] {
        fs::write(machine.jobs.path("update.json"), text).unwrap();
        assert_eq!(state(&machine.jobs), JobState::None);
    }
    drop(begun(&machine.jobs));
    machine.wait_for(JobState::Cancelled);
}

#[test]
fn a_reader_in_the_way_does_not_refuse_a_job_and_one_during_writes_gets_a_whole_file() {
    let machine = Machine::new();
    drop(begun(&machine.jobs));
    let reading = Arc::new(AtomicBool::new(true));
    let readers: Vec<_> = (0..3)
        .map(|_| {
            let (jobs, reading) = (machine.jobs.clone(), Arc::clone(&reading));
            std::thread::spawn(move || {
                while reading.load(Ordering::Relaxed) {
                    let job = jobs.read::<Value>(JobKind::Update).unwrap();
                    assert!(job.is_some_and(|(job, _)| job.steps.len() == 4));
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        })
        .collect();
    for _ in 0..20 {
        let writer = begun(&machine.jobs);
        for _ in 0..5 {
            writer.begin_step(StepName::Look);
            writer.end_step(StepName::Look, StepState::Done);
        }
    }
    reading.store(false, Ordering::Relaxed);
    for reader in readers {
        reader.join().unwrap();
    }
}

#[test]
fn each_kind_of_job_is_named_to_the_next_one() {
    let machine = Machine::new();
    for (title, request, said) in [
        (
            "Google Chrome",
            JobRequest::Install {
                name: "google-chrome".into(),
                revision: "1".into(),
                release: None,
            },
            "Google Chrome is being installed. Try again when it is done.",
        ),
        (
            "Spotify",
            JobRequest::Remove {
                name: "spotify".into(),
                trash: false,
            },
            "Spotify is being removed. Try again when it is done.",
        ),
    ] {
        let _running = machine
            .jobs
            .hold()
            .unwrap()
            .begin::<AppResult>(
                JobKind::App,
                NewJob {
                    title: title.into(),
                    request,
                    ..new_job()
                },
            )
            .unwrap();
        let Err(refused) = machine.jobs.hold_for(Duration::ZERO) else {
            panic!("two jobs ran at once");
        };
        assert_eq!(refused, ActionError::conflict(said));
    }
}

#[test]
fn a_watcher_hears_each_change_and_the_death_of_a_job() {
    let machine = Machine::new();
    let mut watcher = JobWatcher::<Value>::new(machine.jobs.clone(), JobKind::Update).unwrap();
    assert!(watcher.current().is_none());
    let Started::Alone(id) = start_stand_in(machine.dir.path(), Tie::Free).unwrap() else {
        panic!("the job did not begin");
    };
    let mut wait_for = |wanted| {
        let until = Instant::now() + PATIENCE;
        while watcher.current().map(|(_, state)| *state) != Some(wanted) {
            assert!(Instant::now() < until, "no word of {wanted:?}");
            watcher.wait(PATIENCE).unwrap();
        }
    };
    wait_for(JobState::Asking);
    machine.sign("yes");
    wait_for(JobState::Running);
    let pid = Pid::from_raw(id.rsplit_once('-').unwrap().1.parse().unwrap()).unwrap();
    rustix::process::kill_process(pid, Signal::KILL).unwrap();
    wait_for(JobState::Interrupted);
}

#[test]
fn a_result_is_seen_once_and_its_log_is_kept_to_a_mebibyte() {
    let machine = Machine::new();
    let writer = begun(&machine.jobs);
    writer.log("one\n");
    let much = "x".repeat(700 * 1024);
    writer.log(&much);
    writer.log(&much);
    writer.log("after");
    writer.change(|job| job.result = Some(json!("done")));
    let id = writer.id();
    drop(writer);
    machine.jobs.seen(&id).unwrap();
    assert!(machine.jobs.read::<Value>(JobKind::Update).unwrap().unwrap().0.seen);
    let log = machine.jobs.log(JobKind::Update);
    assert!(log.starts_with("one\nxxx"));
    assert!(log.ends_with("The rest of the output was left out.\n"));
    assert!(log.len() < 1024 * 1024);
}

#[test]
fn every_window_hears_what_was_put_away_while_the_other_kind_of_job_runs() {
    for (over, runs) in BOTH_WAYS {
        let machine = Machine::new();
        let id = machine.one_that_is_done(over);
        let _running = machine.begin(runs);
        let mut window = JobWatcher::<Value>::new(machine.jobs.clone(), over).unwrap();
        assert!(!window.current().unwrap().0.seen);
        machine.jobs.seen(&id).unwrap();
        let until = Instant::now() + PATIENCE;
        while !window.current().unwrap().0.seen {
            assert!(Instant::now() < until, "no word that {over:?} was put away");
            window.wait(PATIENCE).unwrap();
        }
    }
}

#[test]
fn an_unreadable_note_of_what_was_seen_is_replaced_and_a_folder_there_is_named() {
    let machine = Machine::new();
    let id = machine.one_that_is_done(JobKind::App);
    let file = machine.jobs.path("seen.json");
    fs::write(&file, "{\"app\": ").unwrap();
    assert!(!machine.is_seen(JobKind::App));
    machine.jobs.seen(&id).unwrap();
    assert!(machine.is_seen(JobKind::App));

    fs::rename(&file, machine.dir.path().join("aside")).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(!machine.is_seen(JobKind::App));
    let refused = machine.jobs.seen(&id).unwrap_err();
    assert!(refused.message.contains("seen.json is in the way"), "{refused}");
}

#[test]
fn a_job_begun_in_the_moment_another_was_put_away_is_not_seen() {
    for (kind, other) in BOTH_WAYS {
        let machine = Machine::new();
        let first = machine.one_that_is_done(kind);
        machine.one_that_is_done(other);
        machine.jobs.seen(&first).unwrap();
        assert!(machine.is_seen(kind) && !machine.is_seen(other));
        let next = machine.begin(kind);
        assert!(!machine.is_seen(kind));
        next.change(|job| job.result = Some(json!("done")));
        assert!(!machine.is_seen(kind));
    }
}

#[test]
fn nothing_is_noted_for_a_job_under_way_or_one_that_is_not_there() {
    let machine = Machine::new();
    let running = machine.begin(JobKind::App);
    machine.jobs.seen(&running.id()).unwrap();
    machine.jobs.seen("1766700000-1").unwrap();
    assert!(!machine.jobs.path("seen.json").exists());
}

const BOTH_WAYS: [(JobKind, JobKind); 2] = [(JobKind::Update, JobKind::App), (JobKind::App, JobKind::Update)];

#[derive(Clone, Copy, Debug)]
enum Turn {
    Begin(JobKind),
    Write,
    End,
    PutAway(JobKind),
    Amend(JobKind),
}

fn turns() -> impl proptest::strategy::Strategy<Value = Vec<Turn>> {
    use Turn::{Amend, Begin, End, PutAway, Write};
    let each = BOTH_WAYS
        .into_iter()
        .flat_map(|(kind, _)| [Begin(kind), PutAway(kind), Amend(kind)]);
    proptest::collection::vec(
        proptest::sample::select(each.chain([Write, End]).collect::<Vec<_>>()),
        1..24,
    )
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]

    #[test]
    fn what_was_put_away_stays_away_whatever_is_written_and_nothing_else_does(turns in turns()) {
        let machine = Machine::new();
        let mut last: Vec<(JobKind, String, bool)> = Vec::new();
        let mut running: Option<(JobKind, Writer<Value>)> = None;
        for turn in turns {
            match turn {
                Turn::Begin(kind) if running.is_none() => {
                    let writer = machine.begin(kind);
                    let id = writer.id();
                    running = Some((kind, writer));
                    last.retain(|(of, ..)| *of != kind);
                    last.push((kind, id, false));
                }
                Turn::Write => {
                    if let Some((_, writer)) = &running {
                        writer.begin_step(StepName::Look);
                    }
                }
                Turn::End => {
                    if let Some((_, writer)) = running.take() {
                        writer.change(|job| job.result = Some(json!("done")));
                    }
                }
                Turn::PutAway(kind) => {
                    if let Some((_, id, is_away)) = last.iter_mut().find(|(of, ..)| *of == kind) {
                        machine.jobs.seen(id).unwrap();
                        *is_away = running.as_ref().is_none_or(|(of, _)| *of != kind);
                    }
                }
                Turn::Amend(kind) if running.is_none() => {
                    if let Some((_, id, _)) = last.iter().find(|(of, ..)| *of == kind) {
                        machine.jobs.amend(kind, id, |job: &mut Job<Value>| job.title.push('.')).unwrap();
                    }
                }
                Turn::Begin(_) | Turn::Amend(_) => {}
            }
            for (kind, id, is_away) in &last {
                let (job, _) = machine.jobs.read::<Value>(*kind).unwrap().unwrap();
                proptest::prop_assert_eq!((&job.id, job.seen), (id, *is_away), "{:?} after {:?}", kind, turn);
            }
        }
    }

    #[test]
    fn progress_never_falls_and_never_passes_its_total(steps in proptest::collection::vec((0..2_000_u64, 1..1_000_u64), 1..12)) {
        let machine = Machine::new();
        let writer = begun(&machine.jobs);
        let total = steps.iter().map(|(_, total)| *total).max().unwrap();
        let mut last = 0;
        for (done, _) in steps {
            writer.progress(StepName::Download, done, total, None);
            let step = writer.job().step(StepName::Download).unwrap().clone();
            let now = step.done.unwrap();
            proptest::prop_assert!(now >= last && now <= total);
            last = now;
        }
    }
}
