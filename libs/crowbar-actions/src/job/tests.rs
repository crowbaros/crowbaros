use super::*;
use rustix::process::kill_process_group;
use serde_json::{Value, json};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    start::start_as(stand_in("job", folder), tie)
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
    assert_eq!(started, Started::TakenBack);
    machine.wait_for(JobState::Cancelled);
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
    let refused = start::start_as(Command::new("/usr/bin/true"), Tie::Free).unwrap_err();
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

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]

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
