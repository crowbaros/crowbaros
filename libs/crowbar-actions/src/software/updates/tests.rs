use super::ready::ReadyUpdates;
use super::run::Machine;
use super::*;
use crate::describe::ActionId;
use crate::dispatch::format_human;
use crate::error::ErrorKind;
use crate::job::{OnProgress, Progress, StepName, StepState};
use crate::vendor_apps::*;
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::package_use::PackageFiles;
use crowbar_ipc::root_helper::{
    AppPackages, AppPackagesPart, CleanUpRequest, MAX_KEPT_PACKAGES, MAX_REQUEST_FRAME, PROTOCOL_VERSION,
    RESTORE_WAITS, RootAct, RootErrorCode, RootReply, RootRequest, Snapshot, SnapshotInventory, UpdateAnswer,
    UpdatePart, UpdateRequest, UpdateStep, UpdateStepState,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const LABEL: &str = "update-20261225-150500";
const PLENTY: u64 = 1 << 40;

fn package(name: &str, from: Option<&str>, to: &str) -> PendingPackage {
    PendingPackage {
        name: name.into(),
        action: if from.is_some() { "update" } else { "install" }.into(),
        from: from.map(str::to_string),
        to: Some(to.into()),
        download: 1000,
        size: 4000,
    }
}

fn versions(packages: &[(&str, &str)]) -> HashMap<String, String> {
    packages
        .iter()
        .map(|(name, version)| (name.to_string(), version.to_string()))
        .collect()
}

fn titled(name: &str) -> String {
    format!("The {name} app")
}

fn item(name: &str, status: VendorAppCheckStatus) -> VendorAppCheckItem {
    VendorAppCheckItem {
        name: name.into(),
        label: titled(name),
        status,
        release: (status == VendorAppCheckStatus::Available).then(|| "v2".into()),
        version: Some("1".into()),
        message: Some(format!("what {name} said")),
        running: Vec::new(),
        download: None,
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Goes {
    #[default]
    Well,
    FailsToDownload,
    FailsToGoInPlace,
    StaysOpen,
    WasInstalledAgain,
    NeverArrives,
}

#[derive(Clone, Default)]
struct Vendors {
    apps: Vec<(&'static str, Goes, Vec<&'static str>)>,
    missed: Vec<VendorAppCheckItem>,
    alone: Vec<VendorAppCheckItem>,
    checked: Vec<VendorAppCheckItem>,
    unreadable: bool,
    up_to_date: bool,
    download: u64,
    uses: Vec<&'static str>,
    apps_unreadable: bool,
    did: Arc<Mutex<Vec<String>>>,
}

struct Plan {
    apps: Vec<PlannedApp>,
    vendors: Vendors,
}

impl Vendors {
    fn none<T>() -> Result<T, ActionError> {
        Err(ActionError::unavailable("not here"))
    }
}

impl VendorAppsPort for Vendors {
    fn list(&self) -> Result<VendorAppList, ActionError> {
        Self::none()
    }
    fn show(&self, _: &VendorAppsShowArgs) -> Result<VendorAppDetails, ActionError> {
        Self::none()
    }
    fn label(&self, name: &str) -> String {
        titled(name)
    }
    fn kind(&self, _: &str) -> Option<crate::vendor_apps::recipe::AppKind> {
        None
    }
    fn is_installed(&self, _: &str) -> bool {
        false
    }
    fn packages_added(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn settle_packages(&self, _: &[String]) -> Result<(), ActionError> {
        Ok(())
    }
    fn discard(&self, _: &str) -> Result<VendorAppDiscardResult, ActionError> {
        Self::none()
    }
    fn save(&self, _: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
        Self::none()
    }
    fn install(
        &self,
        _: &Path,
        _: &VendorAppsInstallArgs,
        _: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError> {
        Self::none()
    }
    fn add_website(
        &self,
        _: &VendorAppsAddWebsiteArgs,
        _: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError> {
        Self::none()
    }
    fn add_shown_website(
        &self,
        _: &ShownWebsite<'_>,
        _: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError> {
        Self::none()
    }
    fn remove(
        &self,
        _: &Path,
        _: &VendorAppsRemoveArgs,
        _: OnProgress<'_>,
    ) -> Result<VendorAppRemoveResult, ActionError> {
        Self::none()
    }
    fn update(&self, _: &Path, _: &[String], _: OnProgress<'_>) -> Result<VendorAppUpdateResult, ActionError> {
        Self::none()
    }
    fn next(&self, _: &VendorAppsNextArgs) -> Result<VendorAppNextResult, ActionError> {
        Self::none()
    }
    fn check(&self, _: &[String]) -> Result<VendorAppCheckResult, ActionError> {
        if self.unreadable {
            return Self::none();
        }
        Ok(VendorAppCheckResult {
            results: self.checked.clone(),
        })
    }
    fn plan_updates(&self, _: OnProgress<'_>) -> Result<Box<dyn PlannedUpdates + '_>, ActionError> {
        if self.unreadable {
            return Self::none();
        }
        let apps = self
            .apps
            .iter()
            .map(|(name, _, packages)| PlannedApp {
                name: name.to_string(),
                label: titled(name),
                from: Some("1".into()),
                release: "v2".into(),
                download: Some(self.download),
                packages: packages.iter().map(ToString::to_string).collect(),
            })
            .collect();
        Ok(Box::new(Plan {
            apps,
            vendors: self.clone(),
        }))
    }
}

impl PlannedUpdates for Plan {
    fn apps(&self) -> &[PlannedApp] {
        &self.apps
    }
    fn reached_a_vendor(&self) -> bool {
        self.vendors.up_to_date || !self.apps.is_empty()
    }
    fn missed(&self) -> &[VendorAppCheckItem] {
        &self.vendors.missed
    }
    fn alone(&self) -> &[VendorAppCheckItem] {
        &self.vendors.alone
    }
    fn note_packages(&self, _: usize) -> Result<(), ActionError> {
        Ok(())
    }
    fn settle_packages(&self) -> Result<(), ActionError> {
        Ok(())
    }
    fn fetch(&self, app: usize, on: OnProgress<'_>, given_up: &(dyn Fn() -> bool + Sync)) -> Result<(), ActionError> {
        let (name, goes, _) = &self.vendors.apps[app];
        self.vendors.did.lock().unwrap().push(format!("fetch {name}"));
        on(Progress::Bytes {
            done: 250,
            total: Some(500),
        });
        match goes {
            Goes::FailsToDownload => Err(ActionError::unavailable("the vendor hung up")),
            Goes::NeverArrives => {
                let soon = Instant::now() + Duration::from_secs(10);
                while !given_up() {
                    assert!(Instant::now() < soon, "{name} is still being downloaded");
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(ActionError::unavailable("given up"))
            }
            _ => Ok(()),
        }
    }
    fn put(&self, app: usize, _: OnProgress<'_>) -> Result<PutInPlace, ActionError> {
        let (name, goes, _) = &self.vendors.apps[app];
        self.vendors.did.lock().unwrap().push(format!("put {name}"));
        if *goes == Goes::FailsToGoInPlace {
            return Err(ActionError::io("no room"));
        }
        Ok(PutInPlace {
            item: VendorAppUpdateItem {
                name: name.to_string(),
                status: match goes {
                    Goes::WasInstalledAgain => "skipped",
                    _ => "updated",
                }
                .into(),
                release: Some("v2".into()),
                version: Some("2".into()),
                message: None,
                root_acts_ran: 0,
            },
            still_running: if [Goes::StaysOpen, Goes::WasInstalledAgain].contains(goes) {
                vec![VendorAppProcess {
                    pid: 7,
                    command: name.to_string(),
                }]
            } else {
                Vec::new()
            },
        })
    }
    fn uses(&self, packages: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError> {
        let vendors = &self.vendors;
        if vendors.apps_unreadable {
            return Err(ActionError::io("zoom: its record is broken"));
        }
        let named: Vec<&str> = packages.keys().map(String::as_str).collect();
        if !named.is_empty() {
            vendors.did.lock().unwrap().push(format!("uses {}", named.join(" ")));
        }
        Ok(named
            .iter()
            .filter(|name| vendors.uses.contains(name))
            .map(ToString::to_string)
            .collect())
    }
}

enum Says {
    Word(RootReply),
    WaitFor(fn(&Job<UpdateResult>) -> bool),
    WaitForThe(&'static str),
    PutsAFolderInTheWay,
    YourTurn(Vec<&'static str>),
    HangUp,
}

struct Rig {
    dir: TempDir,
    jobs: Jobs,
    vendors: Vendors,
    pending: Result<Vec<PendingPackage>, ActionError>,
    installed: Mutex<VecDeque<HashMap<String, String>>>,
    unneeded: Mutex<VecDeque<Result<Vec<&'static str>, ActionError>>>,
    gone_on: Mutex<Vec<Value>>,
    free: u64,
    inventory: Option<RootReply>,
    says: Vec<Says>,
}

fn inventory(count: usize, pending: Option<&str>) -> RootReply {
    let snapshot = |n| Snapshot {
        label: format!("s{n}"),
        created: "2026-12-04 12:00:00 +0000".into(),
        exclusive_bytes: None,
    };
    RootReply::Ok {
        result: json!(SnapshotInventory {
            snapshots: (0..count).map(snapshot).collect(),
            pending: pending.map(str::to_string),
        }),
    }
}

fn step(step: UpdateStep, state: UpdateStepState) -> Says {
    Says::Word(RootReply::Step {
        step,
        state,
        app: None,
        label: (step == UpdateStep::Snapshot && state == UpdateStepState::Done).then(|| LABEL.into()),
        message: None,
    })
}

fn made_a_snapshot() -> Vec<Says> {
    vec![
        Says::Word(RootReply::Running),
        step(UpdateStep::Snapshot, UpdateStepState::Begins),
        step(UpdateStep::Snapshot, UpdateStepState::Done),
        Says::WaitFor(|job| job.update.as_ref().unwrap().snapshot.is_some()),
        step(UpdateStep::System, UpdateStepState::Begins),
        Says::Word(RootReply::Output {
            stream: OutputStream::Stdout,
            text: "mesa-2_1.x86_64.xbps: [1KB 50%] 1KB/s\n[*] Collecting package files\nmesa-2_1: configuring ...\n"
                .into(),
        }),
        step(UpdateStep::System, UpdateStepState::Done),
    ]
}

fn answers(answer: UpdateAnswer) -> Says {
    Says::Word(RootReply::Ok { result: json!(answer) })
}

fn went_well() -> UpdateAnswer {
    UpdateAnswer {
        snapshot: Some(LABEL.into()),
        system: Some(UpdatePart {
            ok: true,
            message: None,
        }),
        ..UpdateAnswer::default()
    }
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::at(dir.path().join("software"));
        let mut says = made_a_snapshot();
        says.push(answers(went_well()));
        Self {
            dir,
            jobs,
            vendors: Vendors {
                download: 500,
                ..Vendors::default()
            },
            pending: Ok(vec![package("mesa", Some("1_1"), "2_1")]),
            installed: Mutex::new(VecDeque::from([
                versions(&[("mesa", "1_1"), ("nano", "9_1")]),
                versions(&[("mesa", "2_1"), ("nano", "9_1"), ("libnew", "1_1")]),
            ])),
            unneeded: Mutex::default(),
            gone_on: Mutex::default(),
            free: PLENTY,
            inventory: Some(inventory(2, None)),
            says,
        }
    }

    fn update(&mut self, without_snapshot: bool) -> (Result<UpdateReport, ActionError>, Vec<RootRequest>) {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let socket = Path::new("/tmp").join(format!(
            "cb-act-up-{}-{}.sock",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let asked = Mutex::new(Vec::new());
        let over = std::sync::atomic::AtomicBool::new(false);
        let says = std::mem::take(&mut self.says);
        let rig = &*self;
        let report = std::thread::scope(|scope| {
            scope.spawn(|| rig.be_the_root_helper(&listener, says, &asked, &over));
            let machine = Machine {
                jobs: &rig.jobs,
                root_helper_socket: &socket,
                vendor_apps: &rig.vendors,
                pending: &|| rig.pending.clone(),
                installed: &|| {
                    let mut installed = rig.installed.lock().unwrap();
                    let next = installed.pop_front().unwrap_or_default();
                    if installed.is_empty() {
                        installed.push_back(next.clone());
                    }
                    Ok(next)
                },
                unneeded: &|| {
                    let next = rig.unneeded.lock().unwrap().pop_front().unwrap_or(Ok(Vec::new()))?;
                    let files = |name: &str| PackageFiles::parse(&format!("/usr/lib/{name}.so"), "");
                    Ok(next.into_iter().map(|name| (name.to_string(), files(name))).collect())
                },
                free: &|| Some(rig.free),
            };
            let report = machine.update(without_snapshot, None, &mut |_, _| {});
            over.store(true, Ordering::Relaxed);
            report.and_then(UpdateReport::answer)
        });
        std::fs::remove_file(&socket).unwrap();
        (report, asked.into_inner().unwrap())
    }

    fn call_off_the_next(&self) {
        let machine = Machine {
            jobs: &self.jobs,
            root_helper_socket: self.dir.path(),
            vendor_apps: &self.vendors,
            pending: &|| Ok(Vec::new()),
            installed: &|| Ok(HashMap::new()),
            unneeded: &|| Ok(BTreeMap::new()),
            free: &|| None,
        };
        drop(machine.begin(self.jobs.hold().unwrap(), false).unwrap());
        while UpdateReport::read(&self.jobs).unwrap().state.is_under_way() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn be_the_root_helper(
        &self,
        listener: &UnixListener,
        says: Vec<Says>,
        asked: &Mutex<Vec<RootRequest>>,
        over: &std::sync::atomic::AtomicBool,
    ) {
        let mut says = Some(says);
        while !over.load(Ordering::Relaxed) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            let soon = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, soon).unwrap();
            let request: RootRequest = framed.read_frame_before(soon).unwrap();
            asked.lock().unwrap().push(request.clone());
            if is_a_look_at_snapshots(&request) {
                if let Some(inventory) = &self.inventory {
                    framed.write_frame_before(inventory, soon).unwrap();
                }
                continue;
            }
            for said in says.take().expect("one update asks once") {
                match said {
                    Says::Word(word) => framed.write_frame_before(&word, soon).unwrap(),
                    Says::HangUp => break,
                    Says::PutsAFolderInTheWay => {
                        let file = self.jobs.folder().join("update.json");
                        std::fs::rename(&file, self.dir.path().join("aside")).unwrap();
                        std::fs::create_dir(&file).unwrap();
                    }
                    Says::WaitForThe(act) => {
                        while !self.did().iter().any(|did| did == act) {
                            assert!(Instant::now() < soon, "{act} has not begun before the next word");
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                    Says::YourTurn(packages) => {
                        let offered = RootReply::YourTurn {
                            restart: vec![RestartReason::Kernel],
                            packages: packages.iter().map(ToString::to_string).collect(),
                        };
                        framed.write_frame_before(&offered, soon).unwrap();
                        match framed.read_frame_before(soon) {
                            Ok(went) => self.gone_on.lock().unwrap().push(went),
                            Err(_) => break,
                        }
                    }
                    Says::WaitFor(is_so) => {
                        while !UpdateReport::read(&self.jobs).unwrap().job.as_ref().is_some_and(is_so) {
                            assert!(Instant::now() < soon, "the file does not say so before the next word");
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                }
            }
        }
    }

    fn snapshot_in_the_file(&self) -> Option<String> {
        UpdateReport::read(&self.jobs).unwrap().job?.update?.snapshot
    }

    fn did(&self) -> Vec<String> {
        self.vendors.did.lock().unwrap().clone()
    }

    fn states(&self) -> Vec<(StepName, StepState)> {
        let job = UpdateReport::read(&self.jobs).unwrap().job.unwrap();
        job.steps.iter().map(|step| (step.step, step.state)).collect()
    }
}

fn is_a_look_at_snapshots(request: &RootRequest) -> bool {
    matches!(request, RootRequest::Act { act: RootAct::Action { thing, .. }, .. } if thing == "snapshots")
}

fn the_update_asked(asked: &[RootRequest]) -> UpdateRequest {
    let updates: Vec<_> = asked
        .iter()
        .filter(|request| !is_a_look_at_snapshots(request))
        .collect();
    let [
        RootRequest::Act {
            act: RootAct::Action { thing, act, args },
            ..
        },
    ] = updates.as_slice()
    else {
        panic!("one update is one act: {asked:?}");
    };
    assert_eq!((thing.as_str(), act.as_str()), ("software", "update-everything"));
    serde_json::from_value(args.clone()).unwrap()
}

fn were_ready(jobs: &Jobs, packages: &[&str], apps: &[&str]) {
    let found = UpdatesFound {
        checked_at: 5,
        packages: Some(packages.iter().map(|name| package(name, Some("1_1"), "2_1")).collect()),
        apps: apps
            .iter()
            .map(|name| item(name, VendorAppCheckStatus::Available))
            .collect(),
        problems: Vec::new(),
    };
    ReadyUpdates::found(jobs, &found).unwrap();
}

fn waits(jobs: &Jobs) -> Vec<String> {
    let ready = ReadyUpdates::read(jobs);
    let packages = ready.packages.into_iter().map(|package| package.name);
    packages.chain(ready.apps.into_iter().map(|app| app.name)).collect()
}

#[test]
fn what_was_updated_another_way_waits_no_more_once_an_update_finds_nothing() {
    let unreachable = || Err(ActionError::unavailable("no mirror"));
    let zoom = || vec![("zoom", Goes::FailsToDownload, vec![])];
    let away = || vec![item("away", VendorAppCheckStatus::Unreachable)];
    let everything = &["nano", "zoom", "away"];
    for (pending, unreadable, up_to_date, apps, missed, left) in [
        (Ok(Vec::new()), false, true, Vec::new(), Vec::new(), &[][..]),
        (Ok(Vec::new()), false, false, Vec::new(), away(), &["away"]),
        (Ok(Vec::new()), true, false, Vec::new(), Vec::new(), &["zoom", "away"]),
        (unreachable(), false, false, zoom(), Vec::new(), &["nano", "zoom"]),
        (unreachable(), false, true, Vec::new(), Vec::new(), &["nano"]),
        (unreachable(), false, true, Vec::new(), away(), &["nano", "away"]),
        (unreachable(), false, false, Vec::new(), away(), everything),
        (unreachable(), true, false, Vec::new(), Vec::new(), everything),
    ] {
        let mut rig = Rig::new();
        were_ready(&rig.jobs, &["nano"], &["zoom", "away"]);
        let reached_somebody = pending.is_ok() || up_to_date || !apps.is_empty();
        rig.installed = Mutex::new(VecDeque::from([versions(&[("nano", "1_1")])]));
        rig.pending = pending;
        rig.vendors.unreadable = unreadable;
        rig.vendors.apps = apps;
        rig.vendors.missed = missed;
        rig.vendors.up_to_date = up_to_date;
        let _ = rig.update(false);
        assert_eq!(waits(&rig.jobs), left);
        assert_eq!(ReadyUpdates::read(&rig.jobs).checked_at > 5, reached_somebody);
    }
}

#[test]
fn an_app_updated_by_itself_waits_no_more_though_no_update_of_everything_ever_ran() {
    let rig = Rig::new();
    were_ready(&rig.jobs, &["nano"], &["zoom", "codex"]);
    let updated = VendorAppUpdateItem {
        name: "zoom".into(),
        status: "updated".into(),
        release: Some("v2".into()),
        version: Some("2".into()),
        message: None,
        root_acts_ran: 0,
    };
    updated_since(&rig.jobs, None, &updated).unwrap();
    assert_eq!(waits(&rig.jobs), ["nano", "codex"]);
    assert_eq!(UpdateReport::read(&rig.jobs).unwrap().state, JobState::None);
}

#[test]
fn an_app_that_was_installed_again_is_left_as_it_is_and_named_nowhere() {
    let mut rig = Rig::new();
    rig.pending = Ok(Vec::new());
    rig.vendors.apps = vec![("zoom", Goes::WasInstalledAgain, vec![])];
    let report = rig.update(false).0.unwrap();
    let result = report.result().unwrap();
    assert!(result.reopen.is_empty(), "{:?}", result.reopen);
    assert!(
        result
            .updated
            .iter()
            .all(|updated| updated.kind == UpdatedKind::Package)
    );
    assert!(result.failed.is_empty());
    assert!(waits(&rig.jobs).is_empty());
}

#[test]
fn an_update_whose_result_cannot_be_written_still_answers_with_it() {
    let mut rig = Rig::new();
    let answer = rig.says.pop().unwrap();
    rig.says.extend([
        Says::WaitFor(|job| job.step(StepName::System).unwrap().state == StepState::Done),
        Says::PutsAFolderInTheWay,
        answer,
    ]);
    let report = rig.update(false).0.unwrap();
    let saved: Job<UpdateResult> = crate::job::kept(&rig.dir.path().join("aside")).unwrap().unwrap();
    assert_eq!(saved.step(StepName::System).unwrap().state, StepState::Done);
    assert!(saved.result.is_none());
    assert_eq!(report.state, JobState::Finished);
    assert_eq!(report.result().unwrap().outcome, UpdateOutcome::Updated);
    let job = report.job.unwrap();
    assert_eq!(job.update.unwrap().snapshot.as_deref(), Some(LABEL));
    assert!(
        rig.jobs
            .log(JobKind::Update)
            .contains("How this went could not be kept.")
    );
}

#[test]
fn a_size_no_disk_holds_is_too_large_and_never_small() {
    for (download, size, app) in [(u64::MAX, u64::MAX, 1), (1, u64::MAX, 1), (1, 1, u64::MAX / 2 + 1)] {
        let mut rig = Rig::new();
        rig.pending = Ok(vec![PendingPackage {
            download,
            size,
            ..package("mesa", Some("1_1"), "2_1")
        }]);
        rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
        rig.vendors.download = app;
        let (report, asked) = rig.update(false);
        assert!(report.unwrap_err().message.contains("almost full"));
        assert!(asked.iter().all(is_a_look_at_snapshots));
    }
}

#[test]
fn an_ask_taken_back_is_told_from_a_look_that_took_too_long() {
    let rig = Rig::new();
    let steps = vec![StepName::Look, StepName::Ask];
    let new = job::NewJob {
        request: job::JobRequest::UpdateEverything {
            without_snapshot: false,
        },
        title: "Update everything".into(),
        steps,
        update: None,
    };
    let writer = rig
        .jobs
        .hold()
        .unwrap()
        .begin::<UpdateResult>(JobKind::Update, new)
        .unwrap();
    writer.begin_step(StepName::Look);
    let looked = taken_back(&rig.jobs, &writer.id());
    assert!(
        looked.message.starts_with("Looking for updates took too long"),
        "{looked}"
    );
    writer.end_step(StepName::Look, StepState::Done);
    writer.begin_step(StepName::Ask);
    let asked = taken_back(&rig.jobs, &writer.id());
    assert!(asked.message.starts_with("Nobody answered the ask in time"), "{asked}");
    assert_eq!([looked.kind, asked.kind], [ErrorKind::Unavailable; 2]);
}

#[test]
fn an_update_is_one_ask_for_packages_and_apps_and_says_what_changed() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("spotify", Goes::Well, vec!["nss"]), ("zoom", Goes::StaysOpen, vec![])];
    rig.vendors.missed = vec![item("late", VendorAppCheckStatus::Unreachable)];
    rig.pending = Ok(vec![
        package("mesa", Some("1_1"), "2_1"),
        package("nano", Some("9_1"), "9_2"),
    ]);
    were_ready(&rig.jobs, &["gone"], &["spotify", "late", "settled"]);
    cleans_up(&mut rig);
    let (report, asked) = rig.update(false);
    let report = report.unwrap();
    assert_eq!(report.state, JobState::Finished);
    assert_eq!(
        the_update_asked(&asked),
        UpdateRequest {
            snapshot: true,
            system: true,
            apps: vec![AppPackages {
                name: "spotify".into(),
                packages: vec!["nss".into()],
            }],
            clean_up: Some(CleanUpRequest::default()),
        }
    );
    let result = report.result().unwrap();
    let told: Vec<_> = result
        .updated
        .iter()
        .map(|updated| (updated.name.as_str(), updated.from.as_deref(), updated.to.as_str()))
        .collect();
    assert_eq!(
        told,
        [
            ("spotify", Some("1"), "v2"),
            ("zoom", Some("1"), "v2"),
            ("libnew", None, "1_1"),
            ("mesa", Some("1_1"), "2_1"),
        ]
    );
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.reopen, [titled("zoom")]);
    let job = report.job.unwrap();
    assert!(!job.can_stop);
    assert_eq!(job.update.unwrap().snapshot.as_deref(), Some(LABEL));
    assert!(
        rig.states().iter().all(|(_, state)| *state == StepState::Done),
        "{:?}",
        rig.states()
    );
    let download = job.steps.iter().find(|step| step.step == StepName::Download).unwrap();
    assert_eq!((download.done, download.total), (Some(3000), Some(3000)));

    let ready = ReadyUpdates::read(&rig.jobs);
    assert_eq!(ready.packages, [package("nano", Some("9_1"), "9_2")]);
    assert_eq!(
        ready.apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
        ["late"]
    );
    assert!(rig.jobs.log(JobKind::Update).contains("configuring"));
    assert!(rig.dir.path().join("software/update.json").exists());
}

#[test]
fn without_a_snapshot_to_make_nothing_is_asked_and_the_reason_is_said() {
    for (change, reason, says) in [
        (
            Box::new(|rig: &mut Rig| rig.inventory = Some(inventory(1, Some("before")))) as Box<dyn Fn(&mut Rig)>,
            NoSnapshotReason::RestorePending,
            "Restart first",
        ),
        (
            Box::new(|rig| rig.inventory = Some(inventory(128, None))),
            NoSnapshotReason::LimitReached,
            "128 snapshots",
        ),
        (
            Box::new(|rig| {
                rig.inventory = Some(RootReply::Error {
                    code: RootErrorCode::Unavailable,
                    message: "No snapshot store".into(),
                });
            }),
            NoSnapshotReason::Unsupported,
            "No snapshot store",
        ),
        (
            Box::new(|rig| rig.inventory = None),
            NoSnapshotReason::Failed,
            "The root helper disconnected",
        ),
        (
            Box::new(|rig| rig.free = 512 * 1024 * 1024 + 5999),
            NoSnapshotReason::DiskAlmostFull,
            "almost full",
        ),
    ] {
        let mut rig = Rig::new();
        rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
        change(&mut rig);
        let (report, asked) = rig.update(false);
        let error = report.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert!(error.message.contains(says), "{error}");
        let can_go_without = reason != NoSnapshotReason::RestorePending;
        assert_eq!(error.message.contains("--without-snapshot"), can_go_without, "{error}");
        assert!(asked.iter().all(is_a_look_at_snapshots), "{asked:?}");
        assert!(rig.did().is_empty());
        let report = UpdateReport::read(&rig.jobs).unwrap();
        let result = report.result().unwrap();
        assert_eq!(result.outcome, UpdateOutcome::NoSnapshot);
        let why = result.no_snapshot.as_ref().unwrap();
        assert_eq!(why.reason, reason);
        let room = (reason == NoSnapshotReason::DiskAlmostFull).then_some(512 * 1024 * 1024 + 6000);
        assert_eq!(why.needed, room);
    }
}

#[test]
fn an_update_without_a_snapshot_looks_at_none_and_asks_for_none() {
    let mut rig = Rig::new();
    rig.free = 0;
    rig.says = vec![
        Says::Word(RootReply::Running),
        step(UpdateStep::System, UpdateStepState::Begins),
        step(UpdateStep::System, UpdateStepState::Done),
        answers(UpdateAnswer {
            snapshot: None,
            ..went_well()
        }),
    ];
    let (report, asked) = rig.update(true);
    assert_eq!(report.unwrap().result().unwrap().outcome, UpdateOutcome::Updated);
    assert_eq!(asked.len(), 1);
    assert!(!the_update_asked(&asked).snapshot);
    assert!(rig.states().contains(&(StepName::Snapshot, StepState::Skipped)));
}

#[test]
fn a_snapshot_that_fails_after_the_yes_changes_nothing() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    rig.says = vec![
        Says::Word(RootReply::Running),
        step(UpdateStep::Snapshot, UpdateStepState::Begins),
        step(UpdateStep::Snapshot, UpdateStepState::Failed),
        Says::Word(RootReply::Error {
            code: RootErrorCode::IoError,
            message: "No space left on device".into(),
        }),
    ];
    let (report, _) = rig.update(false);
    assert!(report.unwrap_err().message.contains("No space left on device"));
    assert!(rig.did().is_empty());
    let report = UpdateReport::read(&rig.jobs).unwrap();
    let result = report.result().unwrap();
    assert_eq!(result.no_snapshot.as_ref().unwrap().reason, NoSnapshotReason::Failed);
    assert!(result.updated.is_empty());
    assert!(rig.states().contains(&(StepName::Snapshot, StepState::Failed)));
    assert!(rig.states().contains(&(StepName::Apps, StepState::Skipped)));
}

#[test]
fn a_restore_that_comes_while_the_question_waits_is_the_reason_and_not_a_snapshot_that_failed() {
    let refused = || {
        Says::Word(RootReply::Error {
            code: RootErrorCode::Conflict,
            message: RESTORE_WAITS.into(),
        })
    };
    let while_the_snapshot_is_made = vec![
        Says::Word(RootReply::Running),
        step(UpdateStep::Snapshot, UpdateStepState::Begins),
        step(UpdateStep::Snapshot, UpdateStepState::Failed),
        refused(),
    ];
    for (without_snapshot, says) in [
        (false, vec![refused()]),
        (true, vec![refused()]),
        (false, while_the_snapshot_is_made),
    ] {
        let mut rig = Rig::new();
        rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
        rig.says = says;
        let (report, _) = rig.update(without_snapshot);
        let said = format!("Nothing was updated. {RESTORE_WAITS}");
        assert_eq!(report.unwrap_err(), ActionError::unavailable(said));
        assert!(rig.did().is_empty());
        let report = UpdateReport::read(&rig.jobs).unwrap();
        let result = report.result().unwrap();
        assert_eq!(result.outcome, UpdateOutcome::NoSnapshot);
        let why = result.no_snapshot.as_ref().unwrap();
        assert_eq!(why.reason, NoSnapshotReason::RestorePending);
    }
}

#[test]
fn a_no_changes_nothing_and_is_the_answer() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    rig.says = vec![Says::Word(RootReply::Error {
        code: RootErrorCode::PermissionDenied,
        message: "Refused at Fulcrum's ask.".into(),
    })];
    let (report, _) = rig.update(false);
    assert_eq!(
        report.unwrap_err(),
        ActionError::permission_denied("Refused at Fulcrum's ask.")
    );
    assert!(rig.did().is_empty());
    let report = UpdateReport::read(&rig.jobs).unwrap();
    assert_eq!(report.result().unwrap().outcome, UpdateOutcome::Refused);
}

#[test]
fn only_the_persons_own_no_reads_as_refused() {
    for message in [
        "Refused: Fulcrum's confirmation did not match the exact requested act.",
        "The root helper refused or closed the connection during handshake.",
    ] {
        let mut rig = Rig::new();
        rig.says = vec![Says::Word(RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            message: message.into(),
        })];
        let (report, _) = rig.update(false);
        assert_eq!(report.unwrap_err(), ActionError::unavailable(message));
        let report = UpdateReport::read(&rig.jobs).unwrap();
        assert_eq!(report.result().unwrap().outcome, UpdateOutcome::Failed);
    }
    let wrong = ActionError::permission_denied("Wrong password, 3 times. Nothing ran.");
    for (password, running, is_a_no) in [(false, false, false), (true, false, true), (true, true, false)] {
        let mut told = run::Told::default();
        (told.password, told.running) = (password, running);
        assert_eq!(told.is_a_no(&wrong), is_a_no);
    }
}

#[test]
fn the_download_is_over_once_all_of_it_is_here_and_the_system_goes_on() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    rig.pending = Ok(vec![
        package("mesa", Some("1_1"), "2_1"),
        package("nano", Some("9_1"), "9_2"),
    ]);
    let said = |text: &str| {
        Says::Word(RootReply::Output {
            stream: OutputStream::Stdout,
            text: text.into(),
        })
    };
    rig.says.truncate(5);
    rig.says.extend([
        said("[*] Collecting package files\nmesa-2_1: configuring ...\n"),
        Says::WaitFor(|job| {
            let (download, system) = (
                job.step(StepName::Download).unwrap(),
                job.step(StepName::System).unwrap(),
            );
            (download.state, download.now.as_deref()) == (StepState::Done, None) && system.state == StepState::Running
        }),
        said("nano-9_2: configuring ...\n"),
        step(UpdateStep::System, UpdateStepState::Done),
        answers(went_well()),
    ]);
    let (report, _) = rig.update(false);
    let job = report.unwrap().job.unwrap();
    assert_eq!(job.step(StepName::Download).unwrap().now, None);
    assert_eq!(rig.did(), ["fetch zoom", "put zoom"]);
}

#[test]
fn an_app_whose_packages_failed_is_not_waited_for() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![
        ("slow", Goes::NeverArrives, vec!["gone"]),
        ("zoom", Goes::Well, vec![]),
        ("needy", Goes::NeverArrives, vec!["gone"]),
    ];
    rig.says.pop();
    let failed = |app: &str| {
        Says::Word(RootReply::Step {
            step: UpdateStep::App,
            state: UpdateStepState::Failed,
            app: Some(app.into()),
            label: None,
            message: Some("no such package".into()),
        })
    };
    let part = |name: &str| AppPackagesPart {
        name: name.into(),
        ok: false,
        message: Some("no such package".into()),
    };
    rig.says.extend([
        Says::WaitForThe("fetch slow"),
        failed("needy"),
        failed("slow"),
        Says::WaitFor(|job| job.step(StepName::Download).unwrap().state == StepState::Done),
        answers(UpdateAnswer {
            apps: vec![part("slow"), part("needy")],
            ..went_well()
        }),
    ]);
    let (report, _) = rig.update(false);
    let report = report.unwrap();
    let failed: Vec<_> = report
        .result()
        .unwrap()
        .failed
        .iter()
        .map(|failed| &failed.name)
        .collect();
    assert_eq!(failed, ["slow", "needy"]);
    assert_eq!(rig.did(), ["fetch slow", "fetch zoom", "put zoom"]);
}

#[test]
fn apps_alone_need_no_ask_no_snapshot_and_no_root_helper() {
    let mut rig = Rig::new();
    rig.pending = Ok(Vec::new());
    rig.free = 0;
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    let (report, asked) = rig.update(false);
    let report = report.unwrap();
    assert!(asked.is_empty());
    assert_eq!(rig.did(), ["fetch zoom", "put zoom"]);
    assert_eq!(report.result().unwrap().updated[0].name, "zoom");
    for skipped in [StepName::Ask, StepName::Snapshot, StepName::System, StepName::CleanUp] {
        assert!(rig.states().contains(&(skipped, StepState::Skipped)));
    }
}

#[test]
fn a_part_that_fails_is_named_and_the_others_go_on() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![
        ("broken", Goes::FailsToDownload, vec![]),
        ("needy", Goes::Well, vec!["gone"]),
        ("stuck", Goes::FailsToGoInPlace, vec![]),
        ("zoom", Goes::Well, vec![]),
    ];
    rig.vendors.missed = vec![item("away", VendorAppCheckStatus::Unreachable)];
    rig.says.pop();
    rig.says.push(answers(UpdateAnswer {
        system: Some(UpdatePart {
            ok: false,
            message: Some("the kernel is held back".into()),
        }),
        apps: vec![AppPackagesPart {
            name: "needy".into(),
            ok: false,
            message: Some("no such package".into()),
        }],
        ..went_well()
    }));
    let (report, _) = rig.update(false);
    let report = report.unwrap();
    let result = report.result().unwrap();
    let failed: Vec<_> = result
        .failed
        .iter()
        .map(|failed| (failed.name.as_str(), failed.message.as_str()))
        .collect();
    assert_eq!(
        failed,
        [
            ("away", "what away said"),
            ("Void packages", "the kernel is held back"),
            ("broken", "the vendor hung up"),
            (
                "needy",
                "The Void packages it needs were not installed. no such package"
            ),
            ("stuck", "no room"),
        ]
    );
    assert!(result.updated.iter().any(|updated| updated.name == "zoom"));
    assert!(!rig.did().contains(&"put needy".to_string()));
    assert!(!rig.did().contains(&"put broken".to_string()));
    assert!(ReadyUpdates::read(&rig.jobs).packages.is_empty());
}

fn cleaned() -> CleanedUp {
    CleanedUp {
        kernels: vec!["6.18.60_1".into()],
        packages: vec!["libmid".into()],
        downloads: 3,
        bytes: 1_100_000_000,
        problems: Vec::new(),
    }
}

fn takes_a_turn() -> [Says; 3] {
    [
        Says::YourTurn(vec!["libmid", "libnew"]),
        step(UpdateStep::CleanUp, UpdateStepState::Begins),
        Says::WaitFor(|job| job.step(StepName::CleanUp).unwrap().state == StepState::Running),
    ]
}

fn cleans_up(rig: &mut Rig) {
    rig.says.pop();
    rig.says.extend(takes_a_turn());
    rig.says.extend([
        step(UpdateStep::CleanUp, UpdateStepState::Done),
        answers(UpdateAnswer {
            clean_up: Some(cleaned()),
            ..went_well()
        }),
    ]);
}

#[test]
fn what_an_app_uses_is_looked_up_before_the_ask_and_again_once_its_new_release_is_in_place() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    rig.vendors.uses = vec!["nss", "libnew", "orphaned-by-the-update"];
    rig.unneeded = Mutex::new(VecDeque::from([
        Ok(vec!["libmid", "nss"]),
        Ok(vec!["libmid", "libnew", "nss", "orphaned-by-the-update"]),
    ]));
    cleans_up(&mut rig);
    let (report, asked) = rig.update(false);
    let report = report.unwrap();
    assert_eq!(the_update_asked(&asked).clean_up.unwrap().keep, ["nss"]);
    assert_eq!(
        *rig.gone_on.lock().unwrap(),
        [json!({ "op": "go_on", "keep": ["libnew"] })]
    );
    assert_eq!(
        rig.did(),
        ["uses libmid nss", "fetch zoom", "put zoom", "uses libmid libnew"]
    );
    let result = report.result().unwrap();
    assert_eq!(result.cleaned, Some(cleaned()));
    assert!(result.restart.is_empty(), "the end of the update has the last word");
    assert_eq!(result.updated[0].name, "zoom");
    assert!(rig.states().iter().all(|(_, state)| *state == StepState::Done));
    let log = rig.jobs.log(JobKind::Update);
    assert!(log.contains("Removed packages nothing used: libmid"), "{log}");
    assert!(log.contains("free their space once that snapshot goes"), "{log}");
}

#[test]
fn a_package_of_an_old_kernel_that_an_app_names_stays_though_no_file_can_name_it() {
    let mut rig = Rig::new();
    rig.vendors.uses = vec!["libnew"];
    rig.unneeded = Mutex::new(VecDeque::from([Ok(vec!["libmid"]), Ok(vec!["libmid"])]));
    cleans_up(&mut rig);
    rig.update(false).0.unwrap();
    assert_eq!(
        *rig.gone_on.lock().unwrap(),
        [json!({ "op": "go_on", "keep": ["libnew"] })]
    );
}

#[test]
fn what_cannot_be_looked_up_keeps_every_package() {
    let broken = || ActionError::unavailable("xbps-query failed");
    for (apps_unreadable, second, why) in [
        (
            true,
            Ok(vec!["libmid"]),
            "What an app uses could not be told, so no package was removed: zoom: its record is broken",
        ),
        (
            false,
            Err(broken()),
            "What no package needs could not be told, so no package was removed: xbps-query failed",
        ),
    ] {
        let mut rig = Rig::new();
        rig.vendors.apps_unreadable = apps_unreadable;
        rig.unneeded = Mutex::new(VecDeque::from([Ok(vec!["libmid", "nss"]), second]));
        cleans_up(&mut rig);
        let report = rig.update(false).0.unwrap();
        assert_eq!(
            *rig.gone_on.lock().unwrap(),
            [json!({ "op": "go_on", "keep": ["libmid", "libnew"] })]
        );
        assert_eq!(rig.jobs.log(JobKind::Update).matches(why).count(), 1);
        assert_eq!(report.result().unwrap().cleaned.as_ref().unwrap().problems, [why]);
    }

    let mut rig = Rig::new();
    rig.unneeded = Mutex::new(VecDeque::from([Err(broken())]));
    let (report, asked) = rig.update(false);
    let why = "What no package needs could not be told, so nothing was cleaned up: xbps-query failed";
    assert_eq!(
        report.unwrap().result().unwrap().cleaned,
        Some(CleanedUp::none(why.into()))
    );
    assert_eq!(the_update_asked(&asked).clean_up, None);
    assert!(rig.states().contains(&(StepName::CleanUp, StepState::Skipped)));

    let mut rig = Rig::new();
    rig.vendors.unreadable = true;
    rig.unneeded = Mutex::new(VecDeque::from([Ok(vec!["nss"])]));
    let (_, asked) = rig.update(false);
    assert_eq!(the_update_asked(&asked).clean_up.unwrap().keep, ["nss"]);
}

#[test]
fn a_clean_up_that_would_keep_more_than_a_request_can_name_is_not_begun_and_says_so() {
    let many: Vec<&str> = (0..=MAX_KEPT_PACKAGES).map(|n| &*format!("lib{n}").leak()).collect();
    let too_many = Some(CleanedUp::none(
        "More packages would have to stay than one request can name, so nothing was cleaned up.".into(),
    ));

    let mut rig = Rig::new();
    rig.vendors.uses = many.clone();
    rig.unneeded = Mutex::new(VecDeque::from([Ok(many.clone())]));
    let (report, asked) = rig.update(false);
    assert_eq!(the_update_asked(&asked).clean_up, None);
    assert_eq!(report.unwrap().result().unwrap().cleaned, too_many);

    let mut rig = Rig::new();
    rig.vendors.uses = many.clone();
    rig.unneeded = Mutex::new(VecDeque::from([Ok(Vec::new()), Ok(many.clone())]));
    rig.says.pop();
    rig.says.push(Says::YourTurn(many));
    let (report, _) = rig.update(false);
    let report = report.unwrap();
    let result = report.result().unwrap();
    assert_eq!(result.outcome, UpdateOutcome::Updated);
    assert_eq!(result.cleaned, too_many);
    assert!(rig.gone_on.lock().unwrap().is_empty());
}

#[test]
fn what_a_snapshot_holds_is_spoken_of_only_when_one_was_made() {
    for without_snapshot in [false, true] {
        let mut rig = Rig::new();
        rig.unneeded = Mutex::new(VecDeque::from([Ok(vec!["libmid"]), Ok(vec!["libmid"])]));
        cleans_up(&mut rig);
        if without_snapshot {
            rig.says.retain(|said| match said {
                Says::Word(RootReply::Step { step, .. }) => *step != UpdateStep::Snapshot,
                Says::WaitFor(_) => false,
                _ => true,
            });
        }
        let report = rig.update(without_snapshot).0.unwrap();
        let log = rig.jobs.log(JobKind::Update);
        assert_eq!(
            log.contains("free their space once that snapshot goes"),
            !without_snapshot,
            "{log}"
        );
        assert_eq!(report.result().unwrap().cleaned, Some(cleaned()));
        let shown = format_human(ActionId::SoftwareProgress, &json!(report));
        assert!(
            shown.contains("Cleaned up 1.1 GB: an old kernel, a package nothing used and old downloads."),
            "{shown}"
        );
        assert_eq!(shown.contains("once that snapshot goes"), !without_snapshot, "{shown}");
    }
}

#[test]
fn an_app_whose_packages_failed_is_not_put_in_place_in_the_turn_either() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("needy", Goes::Well, vec!["gone"]), ("zoom", Goes::Well, vec![])];
    let last = rig.says.pop().unwrap();
    rig.says.push(Says::Word(RootReply::Step {
        step: UpdateStep::App,
        state: UpdateStepState::Failed,
        app: Some("needy".into()),
        label: None,
        message: Some("no such package".into()),
    }));
    rig.says.push(last);
    cleans_up(&mut rig);
    let (report, _) = rig.update(false);
    let report = report.unwrap();
    let failed = &report.result().unwrap().failed;
    assert_eq!(failed.len(), 1);
    assert_eq!(
        failed[0].message,
        "The Void packages it needs were not installed. no such package"
    );
    assert_eq!(rig.did().iter().filter(|did| did.starts_with("put")).count(), 1);
}

#[test]
fn a_root_helper_that_goes_away_in_the_clean_up_leaves_what_was_updated_in_the_result() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    rig.says.pop();
    rig.says.extend(takes_a_turn());
    rig.says.push(Says::HangUp);
    let (report, _) = rig.update(false);
    let report = report.unwrap();
    let result = report.result().unwrap();
    assert_eq!(result.outcome, UpdateOutcome::Updated);
    assert_eq!(result.updated[0].name, "zoom");
    assert!(result.failed.is_empty());
    let cleaned = result.cleaned.as_ref().unwrap();
    assert!(cleaned.problems[0].contains("is not known"), "{cleaned:?}");
    assert_eq!(result.restart, [RestartReason::Kernel]);
    assert!(rig.states().contains(&(StepName::CleanUp, StepState::Failed)));
}

#[test]
fn a_restart_the_update_needs_is_kept_before_the_clean_up_beside_one_nobody_answered() {
    for (last_word, after) in [
        (Some(vec![]), vec![RestartReason::GraphicsDriver]),
        (None, vec![RestartReason::GraphicsDriver, RestartReason::Kernel]),
    ] {
        let mut rig = Rig::new();
        rig.says.pop();
        rig.says.push(answers(UpdateAnswer {
            restart: vec![RestartReason::GraphicsDriver],
            ..went_well()
        }));
        rig.update(false).0.unwrap();
        rig.says = made_a_snapshot();
        rig.says.push(Says::YourTurn(Vec::new()));
        rig.says.push(Says::WaitFor(|job| {
            job.ended_cleaning_up() && job.restart_on_offer() == [RestartReason::GraphicsDriver, RestartReason::Kernel]
        }));
        rig.says.push(match last_word {
            Some(restart) => answers(UpdateAnswer {
                restart,
                clean_up: Some(cleaned()),
                ..went_well()
            }),
            None => Says::HangUp,
        });
        let job = rig.update(false).0.unwrap().job.unwrap();
        assert_eq!(job.restart_on_offer(), after);
        assert_eq!(job.update.unwrap().restart, [RestartReason::GraphicsDriver]);
    }
}

#[test]
fn what_went_is_still_told_when_the_log_made_room_for_the_result() {
    let mut rig = Rig::new();
    let answer = || {
        answers(UpdateAnswer {
            clean_up: Some(CleanedUp {
                problems: vec!["Kernel 6.18.61_1 was not removed.".into()],
                ..cleaned()
            }),
            ..went_well()
        })
    };
    rig.says.pop();
    rig.says.extend(takes_a_turn());
    rig.says.extend([Says::PutsAFolderInTheWay, answer()]);
    let report = rig.update(false).0.unwrap();
    assert_eq!(report.result().unwrap().cleaned.as_ref().unwrap().downloads, 3);
    let log = rig.jobs.log(JobKind::Update);
    assert!(!log.contains("configuring"), "{log}");
    for said in [
        "Removed old kernels: 6.18.60_1\n",
        "Kernel 6.18.61_1 was not removed.\n",
    ] {
        assert_eq!(log.matches(said).count(), 1, "{log}");
    }
    let file = rig.jobs.folder().join("update.json");
    std::fs::rename(&file, rig.dir.path().join("folder")).unwrap();
    std::fs::rename(rig.dir.path().join("aside"), &file).unwrap();
    while UpdateReport::read(&rig.jobs).unwrap().state.is_under_way() {
        std::thread::sleep(Duration::from_millis(1));
    }
    let kept = UpdateReport::read(&rig.jobs).unwrap();
    assert_eq!(kept.state, JobState::Interrupted);
    assert!(kept.job.unwrap().ended_cleaning_up());
}

#[test]
fn what_went_is_said_in_words() {
    let words = |kernels: usize, packages: usize, downloads| {
        cleaned_words(&CleanedUp {
            kernels: vec![String::new(); kernels],
            packages: vec![String::new(); packages],
            downloads,
            ..CleanedUp::default()
        })
    };
    for (kernels, packages, downloads, said) in [
        (1, 6, 9, "an old kernel, 6 packages nothing used and old downloads"),
        (2, 1, 0, "2 old kernels and a package nothing used"),
        (0, 0, 1, "old downloads"),
    ] {
        assert_eq!(words(kernels, packages, downloads).as_deref(), Some(said));
    }
    assert_eq!(words(0, 0, 0), None);
}

#[test]
fn a_root_helper_that_goes_away_after_the_yes_leaves_what_it_did_unknown() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    rig.says.pop();
    rig.says.push(Says::HangUp);
    rig.vendors.apps[0].1 = Goes::NeverArrives;
    let (report, _) = rig.update(false);
    let error = report.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert!(error.message.contains("is not known"), "{error}");
    assert!(!rig.did().contains(&"put zoom".to_string()));
    assert_eq!(rig.snapshot_in_the_file().as_deref(), Some(LABEL));
    let past = past_updates(&rig.jobs);
    assert_eq!((past[0].snapshot.as_str(), past[0].changed), (LABEL, None));
}

#[test]
fn a_look_that_finds_nothing_or_reaches_nobody_asks_nothing() {
    let mut rig = Rig::new();
    rig.pending = Ok(Vec::new());
    let (report, asked) = rig.update(false);
    assert_eq!(report.unwrap().result().unwrap().outcome, UpdateOutcome::NothingToDo);
    assert!(asked.is_empty());

    let mut rig = Rig::new();
    rig.pending = Err(ActionError::unavailable("no network"));
    rig.vendors.unreadable = true;
    let (report, asked) = rig.update(false);
    assert_eq!(report.unwrap_err(), ActionError::unavailable("no network"));
    assert!(asked.is_empty());
}

#[test]
fn void_out_of_reach_is_named_and_the_apps_are_updated() {
    let mut rig = Rig::new();
    rig.pending = Err(ActionError::unavailable("no mirror"));
    rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
    let (report, asked) = rig.update(false);
    let report = report.unwrap();
    let result = report.result().unwrap();
    assert!(asked.is_empty());
    assert_eq!(result.failed[0].message, "no mirror");
    assert_eq!(result.failed[0].kind, FailedKind::UncheckedVoid);
    assert_eq!(result.updated[0].name, "zoom");
    assert!(rig.jobs.log(JobKind::Update).contains("Void packages: no mirror"));
}

#[test]
fn vendors_that_cannot_be_looked_up_are_no_app_that_failed() {
    let mut rig = Rig::new();
    rig.vendors.unreadable = true;
    let (report, _) = rig.update(false);
    let report = report.unwrap();
    let result = report.result().unwrap();
    assert_eq!(result.outcome, UpdateOutcome::Updated);
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.failed[0].kind, FailedKind::UncheckedVendors);
    assert!(rig.jobs.log(JobKind::Update).contains("Vendor apps: not here"));
}

#[test]
fn an_app_updated_by_itself_leaves_the_failures_and_the_rest_of_the_result_stays() {
    let mut rig = Rig::new();
    rig.vendors.apps = vec![
        ("broken", Goes::FailsToDownload, vec![]),
        ("stuck", Goes::FailsToGoInPlace, vec![]),
    ];
    rig.says.pop();
    rig.says.push(answers(UpdateAnswer {
        restart: vec![RestartReason::Kernel],
        ..went_well()
    }));
    let vendors = Vendors {
        checked: vec![item("broken", VendorAppCheckStatus::Available)],
        ..Vendors::default()
    };
    check_with(&rig.jobs, &vendors, &|| Ok(Vec::new())).unwrap();
    let before = rig.update(false).0.unwrap();
    let id = before.job.as_ref().unwrap().id.clone();
    let updated = |name: &str| VendorAppUpdateItem {
        name: name.into(),
        status: "updated".into(),
        release: Some("v2".into()),
        version: Some("2".into()),
        message: None,
        root_acts_ran: 0,
    };
    updated_since(&rig.jobs, Some("another-1"), &updated("stuck")).unwrap();
    updated_since(&rig.jobs, Some(&id), &updated("mesa")).unwrap();
    assert_eq!(UpdateReport::read(&rig.jobs).unwrap(), before);

    updated_since(&rig.jobs, Some(&id), &updated("broken")).unwrap();
    let after = UpdateReport::read(&rig.jobs).unwrap();
    let result = after.result().unwrap();
    assert_eq!(result.failed, before.result().unwrap().failed[1..]);
    assert_eq!(result.restart, [RestartReason::Kernel]);
    assert_eq!(
        (result.updated[0].name.as_str(), result.updated[0].from.as_deref()),
        ("broken", Some("1"))
    );
    assert_eq!(result.updated[0].shown(), titled("broken"));
    assert!(!after.job.unwrap().seen);
    assert!(ReadyUpdates::read(&rig.jobs).apps.is_empty());
}

#[test]
fn an_app_updated_after_it_failed_says_its_old_version_whoever_takes_it_out_first() {
    use crate::vendor_apps::catalog::Machine;
    use std::time::UNIX_EPOCH;

    for taken_out_first in [false, true] {
        let mut rig = Rig::new();
        let vendors = Vendors {
            checked: vec![item("away", VendorAppCheckStatus::Available)],
            ..Vendors::default()
        };
        check_with(&rig.jobs, &vendors, &|| Ok(Vec::new())).unwrap();
        rig.vendors.apps = vec![("broken", Goes::FailsToDownload, vec![])];
        rig.vendors.missed = vec![VendorAppCheckItem {
            version: None,
            ..item("away", VendorAppCheckStatus::Unreachable)
        }];
        let id = rig.update(false).0.unwrap().job.unwrap().id;
        assert_eq!(waits(&rig.jobs), ["broken", "away"]);

        let machine = Machine::of(rig.dir.path().join("home"));
        let installed_at = ReadyUpdates::read(&rig.jobs).checked_at + 1;
        for name in ["broken", "away"] {
            let record = machine.install_record(name);
            std::fs::create_dir_all(record.parent().unwrap()).unwrap();
            std::fs::write(&record, "{}").unwrap();
            let written_at = UNIX_EPOCH + Duration::from_secs(installed_at);
            std::fs::File::open(&record).unwrap().set_modified(written_at).unwrap();
        }
        if taken_out_first {
            ReadyUpdates::leave_what_waits(&rig.jobs, &HashMap::new(), &machine, installed_at).unwrap();
            assert!(waits(&rig.jobs).is_empty());
        }
        for name in ["broken", "away"] {
            let updated = VendorAppUpdateItem {
                name: name.into(),
                status: "updated".into(),
                release: Some("v2".into()),
                version: Some("2".into()),
                message: None,
                root_acts_ran: 0,
            };
            updated_since(&rig.jobs, Some(&id), &updated).unwrap();
            let report = UpdateReport::read(&rig.jobs).unwrap();
            let first = &report.result().unwrap().updated[0];
            assert_eq!((first.name.as_str(), first.from.as_deref()), (name, Some("1")));
        }
        assert!(waits(&rig.jobs).is_empty());
        assert!(
            UpdateReport::read(&rig.jobs)
                .unwrap()
                .result()
                .unwrap()
                .failed
                .is_empty()
        );
    }
}

#[test]
fn a_restart_nobody_answered_is_offered_by_the_next_update_too() {
    let mut rig = Rig::new();
    rig.says.pop();
    rig.says.push(answers(UpdateAnswer {
        restart: vec![RestartReason::Kernel],
        ..went_well()
    }));
    let first = rig.update(false).0.unwrap();
    assert_eq!(first.result().unwrap().restart, [RestartReason::Kernel]);
    rig.pending = Ok(Vec::new());
    rig.call_off_the_next();
    let (called_off, state) = rig.jobs.read::<UpdateResult>(JobKind::Update).unwrap().unwrap();
    assert_eq!(state, JobState::Cancelled);
    assert_eq!(called_off.restart_on_offer(), [RestartReason::Kernel]);
    let again = rig.update(false).0.unwrap();
    assert_eq!(again.result().unwrap().outcome, UpdateOutcome::NothingToDo);
    assert_eq!(again.result().unwrap().restart, [RestartReason::Kernel]);
    rig.jobs.seen(&again.job.unwrap().id).unwrap();
    let later = rig.update(false).0.unwrap();
    assert!(later.result().unwrap().restart.is_empty());
}

#[test]
fn an_update_remembers_the_snapshots_of_the_last_three_and_how_much_each_changed() {
    let mut rig = Rig::new();
    let held = rig.jobs.hold().unwrap();
    let cut_short = held
        .begin::<UpdateResult>(
            JobKind::Update,
            job::NewJob {
                request: job::JobRequest::UpdateEverything {
                    without_snapshot: false,
                },
                title: "Update everything".into(),
                steps: Vec::new(),
                update: None,
            },
        )
        .unwrap();
    cut_short.change(|job| {
        job.can_stop = false;
        job.update = Some(job::UpdateNotes {
            snapshot: Some("update-20261201-000000".into()),
            ..job::UpdateNotes::default()
        });
    });
    drop(cut_short);
    while UpdateReport::read(&rig.jobs).unwrap().state != JobState::Interrupted {
        std::thread::sleep(Duration::from_millis(1));
    }
    let known = |report: UpdateReport| -> Vec<(String, Option<usize>)> {
        let notes = report.job.unwrap().update.unwrap();
        notes
            .before
            .into_iter()
            .map(|past| (past.snapshot, past.changed))
            .collect()
    };
    let mut before = Vec::new();
    for _ in 0..4 {
        rig.says = made_a_snapshot();
        rig.says.push(answers(went_well()));
        rig.installed = Mutex::new(VecDeque::from([
            versions(&[("mesa", "1_1")]),
            versions(&[("mesa", "2_1")]),
        ]));
        before.push(known(rig.update(false).0.unwrap()));
    }
    let interrupted = ("update-20261201-000000".to_string(), None);
    let done = (LABEL.to_string(), Some(1));
    assert_eq!(before[0], std::slice::from_ref(&interrupted));
    assert_eq!(before[1], [done.clone(), interrupted.clone()]);
    assert_eq!(before[2], [done.clone(), done.clone(), interrupted]);
    assert_eq!(before[3], [done.clone(), done.clone(), done]);
}

#[test]
fn a_second_update_is_refused_while_one_runs() {
    let mut rig = Rig::new();
    let jobs = rig.jobs.clone();
    let held = jobs.hold().unwrap();
    let (report, asked) = rig.update(false);
    assert_eq!(report.unwrap_err().kind, ErrorKind::Conflict);
    assert!(asked.is_empty());
    drop(held);
}

#[test]
fn a_check_keeps_what_it_found_and_a_side_out_of_reach_keeps_what_it_had() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::at(dir.path().join("software"));
    let mut vendors = Vendors {
        checked: vec![
            item("zoom", VendorAppCheckStatus::Available),
            item("codex", VendorAppCheckStatus::UpToDate),
        ],
        ..Vendors::default()
    };
    let mesa = package("mesa", Some("1_1"), "2_1");
    let found = check_with(&jobs, &vendors, &|| Ok(vec![package("mesa", Some("1_1"), "2_1")])).unwrap();
    assert_eq!(found.apps.len(), 2);
    let ready = ReadyUpdates::read(&jobs);
    assert_eq!((ready.count(), ready.checked_at), (2, found.checked_at));

    let found = check_with(&jobs, &vendors, &|| Err(ActionError::unavailable("no mirror"))).unwrap();
    assert_eq!(found.packages, None);
    assert_eq!(found.problems[0].source, UpdateSource::Void);
    assert_eq!(ReadyUpdates::read(&jobs).packages, std::slice::from_ref(&mesa));

    vendors.checked = vec![item("zoom", VendorAppCheckStatus::Unreachable)];
    check_with(&jobs, &vendors, &|| Ok(Vec::new())).unwrap();
    let ready = ReadyUpdates::read(&jobs);
    assert!(ready.packages.is_empty());
    assert_eq!(ready.apps[0].name, "zoom");

    vendors.checked = vec![item("codex", VendorAppCheckStatus::UpToDate)];
    let whole = check_with(&jobs, &vendors, &|| Ok(Vec::new())).unwrap();
    assert_eq!(ReadyUpdates::read(&jobs).complete_at, whole.checked_at);

    vendors.checked = vec![item("zoom", VendorAppCheckStatus::Unreachable)];
    let nobody = check_with(&jobs, &vendors, &|| Err(ActionError::unavailable("no network")));
    assert_eq!(nobody.unwrap_err().kind, ErrorKind::Unavailable);
}

#[test]
fn an_odd_lock_of_what_is_ready_is_named_and_stops_no_update() {
    let mut rig = Rig::new();
    were_ready(&rig.jobs, &["mesa"], &[]);
    let own = rig.dir.path().join("own");
    std::fs::write(&own, "the person's own").unwrap();
    let lock = rig.jobs.folder().join("ready.lock");
    std::fs::rename(&lock, rig.dir.path().join("aside")).unwrap();
    std::os::unix::fs::symlink(&own, &lock).unwrap();
    let refused = check_with(&rig.jobs, &rig.vendors, &|| Ok(Vec::new())).unwrap_err();
    assert!(refused.message.contains("ready.lock is in the way"), "{refused}");
    let report = rig.update(false).0.unwrap();
    assert_eq!(report.result().unwrap().outcome, UpdateOutcome::Updated);
    assert!(
        rig.jobs
            .log(JobKind::Update)
            .contains("Move it elsewhere, then try again.")
    );
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "the person's own");
}

#[test]
fn a_look_is_whole_when_void_and_a_vendor_answered() {
    use VendorAppCheckStatus::{Available, Failed, Unreachable, UpToDate, UpdatesItself};
    let void_missed = [UpdateProblem {
        source: UpdateSource::Void,
        message: "503".into(),
    }];
    for (statuses, problems, whole) in [
        (&[][..], &[][..], true),
        (&[UpdatesItself, Failed], &[], true),
        (&[Unreachable, UpToDate], &[], true),
        (&[Available], &void_missed, false),
        (&[Unreachable, UpdatesItself], &[], false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::at(dir.path().join("software"));
        let look = |checked_at, statuses: &[VendorAppCheckStatus], problems: &[UpdateProblem]| UpdatesFound {
            checked_at,
            packages: None,
            apps: statuses.iter().map(|status| item("zoom", *status)).collect(),
            problems: problems.to_vec(),
        };
        ReadyUpdates::found(&jobs, &look(10, &[], &[])).unwrap();
        let next = look(20, statuses, problems);
        assert_eq!(next.out_of_reach().is_none(), whole, "{statuses:?}");
        ReadyUpdates::found(&jobs, &next).unwrap();
        let ready = ReadyUpdates::read(&jobs);
        assert_eq!((ready.checked_at, ready.complete_at), (20, if whole { 20 } else { 10 }));
    }
}

#[test]
fn an_app_waits_until_it_is_installed_again_or_removed_or_its_own_recipe_is_saved() {
    use crate::vendor_apps::catalog::Machine;
    use std::time::UNIX_EPOCH;

    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::at(dir.path().join("software"));
    let machine = Machine::of(dir.path().join("home"));
    let app = item("zoom", VendorAppCheckStatus::Available);
    let looked = UpdatesFound {
        checked_at: 1000,
        packages: Some(Vec::new()),
        apps: vec![app],
        problems: Vec::new(),
    };
    let record = machine.install_record("zoom");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    ReadyUpdates::found(&jobs, &looked).unwrap();
    let waits_at = |now| {
        ReadyUpdates::leave_what_waits(&jobs, &HashMap::new(), &machine, now).unwrap();
        let waits = !ReadyUpdates::read(&jobs).apps.is_empty();
        ReadyUpdates::found(&jobs, &looked).unwrap();
        waits
    };
    assert!(waits_at(2000));
    let written_at = |at| UNIX_EPOCH + Duration::from_secs(at);
    let recipe = machine.own_recipe("zoom");
    std::fs::create_dir_all(recipe.parent().unwrap()).unwrap();
    for file in [&recipe, &record] {
        std::fs::write(file, "{}").unwrap();
        for (written, waits) in [(1001, false), (2000, false), (2001, true), (900, true), (1000, true)] {
            std::fs::File::open(file)
                .unwrap()
                .set_modified(written_at(written))
                .unwrap();
            assert_eq!(waits_at(2000), waits, "{} {written}", file.display());
        }
    }
    std::fs::File::open(&record)
        .unwrap()
        .set_modified(written_at(2000))
        .unwrap();
    assert!(!machine.was_changed_between("zoom", u64::MAX, u64::MAX));
    std::fs::rename(record.parent().unwrap(), dir.path().join("elsewhere")).unwrap();
    assert!(!waits_at(2000));
}

#[test]
fn an_app_that_no_update_takes_is_told_until_it_is_installed_again_or_removed() {
    use crate::vendor_apps::catalog::Machine;
    use std::time::UNIX_EPOCH;

    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::at(dir.path().join("software"));
    let machine = Machine::of(dir.path().join("home"));
    let held = item("zoom", VendorAppCheckStatus::Held);
    let looked = UpdatesFound {
        checked_at: 1000,
        packages: Some(Vec::new()),
        apps: vec![held.clone()],
        problems: Vec::new(),
    };
    let left_at = |now| {
        ReadyUpdates::found(&jobs, &looked).unwrap();
        ReadyUpdates::leave_what_waits(&jobs, &HashMap::new(), &machine, now).unwrap();
        let ready = ReadyUpdates::read(&jobs);
        assert_eq!(ready.count(), 0);
        ready.held
    };
    let write_at = |file: &Path, at| {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "{}").unwrap();
        let at = UNIX_EPOCH + Duration::from_secs(at);
        std::fs::File::open(file).unwrap().set_modified(at).unwrap();
    };
    let record = machine.install_record("zoom");
    write_at(&record, 900);
    write_at(&machine.own_recipe("zoom"), 1500);
    assert_eq!(left_at(2000), std::slice::from_ref(&held));
    write_at(&record, 1500);
    assert!(left_at(2000).is_empty());
    std::fs::rename(record.parent().unwrap(), dir.path().join("elsewhere")).unwrap();
    assert!(left_at(2000).is_empty());
}

#[test]
fn an_update_of_everything_tells_an_app_it_may_not_take_from_one_that_waits() {
    let mut rig = Rig::new();
    were_ready(&rig.jobs, &[], &["mine", "away"]);
    let mine = VendorAppCheckItem {
        version: None,
        ..item("mine", VendorAppCheckStatus::Held)
    };
    rig.vendors.missed = vec![mine.clone(), item("away", VendorAppCheckStatus::Unreachable)];
    let report = rig.update(false).0.unwrap();
    let failed = &report.result().unwrap().failed[0];
    assert_eq!((failed.kind, failed.version.as_deref()), (FailedKind::Held, Some("1")));
    assert_eq!(waits(&rig.jobs), ["away"]);
    assert_eq!(ReadyUpdates::read(&rig.jobs).held, [mine]);
}

#[test]
fn an_app_updated_alone_waits_after_an_update_of_everything_and_has_not_failed() {
    let vault = VendorAppCheckItem {
        message: Some("Only root can change its files.".into()),
        ..item("vault", VendorAppCheckStatus::Available)
    };
    for others in [false, true] {
        let mut rig = Rig::new();
        rig.vendors.alone = vec![vault.clone()];
        rig.vendors.up_to_date = true;
        if others {
            rig.vendors.apps = vec![("zoom", Goes::Well, vec![])];
        } else {
            rig.pending = Ok(Vec::new());
        }
        let job = rig.update(false).0.unwrap().job.unwrap();
        let result = job.result.unwrap();
        let outcome = if others {
            UpdateOutcome::Updated
        } else {
            UpdateOutcome::NothingToDo
        };
        assert_eq!(result.outcome, outcome);
        assert_eq!(
            (result.failed.as_slice(), result.alone.as_slice()),
            (&[][..], std::slice::from_ref(&vault))
        );
        let ready = ReadyUpdates::read(&rig.jobs);
        assert_eq!(ready.apps, std::slice::from_ref(&vault));
        assert_eq!((ready.count(), ready.count_of_everything()), (1, 0));

        let updated = VendorAppUpdateItem {
            name: "vault".into(),
            status: "updated".into(),
            release: Some("v2".into()),
            version: None,
            message: None,
            root_acts_ran: 1,
        };
        let long_ago = 1_000;
        rig.jobs
            .amend(JobKind::Update, &job.id, |job: &mut Job<UpdateResult>| {
                job.result.as_mut().unwrap().finished_at = long_ago;
            })
            .unwrap();
        let before = now();
        updated_since(&rig.jobs, Some(&job.id), &updated).unwrap();
        assert_eq!(ReadyUpdates::read(&rig.jobs).count(), 0);
        let report = UpdateReport::read(&rig.jobs).unwrap();
        let result = report.result().unwrap();
        assert!(result.alone.is_empty());
        assert_eq!(result.outcome, UpdateOutcome::Updated);
        if others {
            assert_eq!(result.finished_at, long_ago);
        } else {
            assert!((before..=now()).contains(&result.finished_at));
        }
        let first = &result.updated[0];
        assert_eq!(
            (first.shown(), first.from.as_deref()),
            (vault.label.as_str(), vault.version.as_deref())
        );
    }
}

#[test]
fn an_app_updated_alone_puts_no_result_before_the_updates_that_were_found_since() {
    let failed = |kind, name: &str| NotUpdated {
        kind,
        name: name.into(),
        label: None,
        version: None,
        message: "Install it again.".into(),
    };
    let held = failed(FailedKind::Held, "held");
    let itself = failed(FailedKind::App, "vault");
    let nothing = (UpdateOutcome::NothingToDo, 0, true);
    let updated = |keeps_its_time| (UpdateOutcome::Updated, 1, keeps_its_time);
    for (found_at, others, failed, expected) in [
        (2_000, &["mesa"][..], vec![], nothing),
        (2_000, &["mesa"], vec![itself.clone()], nothing),
        (2_000, &["mesa"], vec![itself.clone(), held.clone()], updated(true)),
        (2_000, &["mesa"], vec![held], updated(true)),
        (2_000, &[], vec![itself], updated(false)),
        (2_000, &[], vec![], updated(false)),
        (500, &["mesa"], vec![], updated(false)),
    ] {
        let mut rig = Rig::new();
        rig.vendors.alone = vec![item("vault", VendorAppCheckStatus::Available)];
        rig.vendors.up_to_date = true;
        rig.pending = Ok(Vec::new());
        let job = rig.update(false).0.unwrap().job.unwrap();
        let ended_at = 1_000;
        rig.jobs
            .amend(JobKind::Update, &job.id, |job: &mut Job<UpdateResult>| {
                let result = job.result.as_mut().unwrap();
                result.finished_at = ended_at;
                if failed.iter().any(|failed| failed.name == "vault") {
                    result.alone.clear();
                }
                result.failed = failed;
            })
            .unwrap();
        let ready = ReadyUpdates {
            checked_at: found_at,
            packages: others.iter().map(|name| package(name, Some("1_1"), "2_1")).collect(),
            apps: vec![item("vault", VendorAppCheckStatus::Available)],
            ..ReadyUpdates::default()
        };
        std::fs::write(ReadyUpdates::file(&rig.jobs), serde_json::to_vec(&ready).unwrap()).unwrap();

        waits_no_more(&rig.jobs, "vault", Some("v2")).unwrap();
        assert_eq!(waits(&rig.jobs), others);
        let report = UpdateReport::read(&rig.jobs).unwrap();
        let result = report.result().unwrap();
        assert!(result.alone.is_empty());
        assert_eq!(
            (result.outcome, result.updated.len(), result.finished_at == ended_at),
            expected,
            "{found_at} {others:?}"
        );
    }
}

#[test]
fn a_look_that_began_before_a_command_updated_an_app_does_not_list_it_again_and_one_right_after_counts() {
    let rig = Rig::new();
    were_ready(&rig.jobs, &["nano"], &[]);
    waits_no_more(&rig.jobs, "vault", Some("v2")).unwrap();
    let settled_at = ReadyUpdates::read(&rig.jobs).settled_at;
    for (checked_at, left) in [(settled_at - 1, "nano"), (settled_at, "vault")] {
        let look = UpdatesFound {
            checked_at,
            packages: Some(Vec::new()),
            apps: vec![item("vault", VendorAppCheckStatus::Available)],
            problems: Vec::new(),
        };
        ReadyUpdates::found(&rig.jobs, &look).unwrap();
        assert_eq!(waits(&rig.jobs), [left]);
    }
}

#[test]
fn an_app_that_is_gone_is_no_longer_among_those_an_update_left_out_nor_among_those_that_wait() {
    let mut rig = Rig::new();
    rig.vendors.alone = ["vault", "other"]
        .map(|name| item(name, VendorAppCheckStatus::Available))
        .to_vec();
    rig.vendors.up_to_date = true;
    rig.pending = Ok(Vec::new());
    rig.update(false).0.unwrap();
    assert_eq!(waits(&rig.jobs), ["vault", "other"]);
    waits_no_more(&rig.jobs, "vault", None).unwrap();
    assert_eq!(waits(&rig.jobs), ["other"]);
    let report = UpdateReport::read(&rig.jobs).unwrap();
    let result = report.result().unwrap();
    assert_eq!(result.alone, [item("other", VendorAppCheckStatus::Available)]);
    assert!(result.updated.is_empty());
    assert_eq!(result.outcome, UpdateOutcome::NothingToDo);
}

#[test]
fn what_is_ready_is_old_after_ten_minutes_or_a_start_of_the_machine() {
    let ready = ReadyUpdates {
        checked_at: 10_000,
        ..ReadyUpdates::default()
    };
    for (now, up, old) in [
        (10_600, 90_000, false),
        (10_601, 90_000, true),
        (10_060, 60, false),
        (10_061, 60, true),
        (9_999, 90_000, true),
    ] {
        assert_eq!(ready.is_old_at(now, up), old, "{now} {up}");
    }
}

#[test]
fn an_install_that_found_the_system_behind_makes_the_last_look_old_until_void_is_looked_at_later() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::at(dir.path().join("software"));
    let look = |checked_at, packages| {
        let found = UpdatesFound {
            checked_at,
            packages,
            apps: Vec::new(),
            problems: Vec::new(),
        };
        ReadyUpdates::found(&jobs, &found).unwrap();
        let ready = ReadyUpdates::read(&jobs);
        assert_eq!(ready.is_old_at(checked_at, 90_000), ready.is_behind());
        assert_eq!(ready.is_up_to_date(), !ready.is_behind());
        ready.is_behind()
    };
    assert!(!look(1_000, Some(Vec::new())));
    ReadyUpdates::note_behind(&jobs, 1_010).unwrap();
    assert!(look(1_009, Some(Vec::new())), "a look that began before");
    assert!(look(1_020, None), "a look that Void did not answer");
    assert!(!look(1_021, Some(Vec::new())));
    ReadyUpdates::note_behind(&jobs, now() + 9_000).unwrap();
    assert!(!look(1_022, Some(Vec::new())), "a time yet to come");
}

#[test]
fn a_look_counts_after_a_clock_that_was_ahead_is_put_right() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::at(dir.path().join("software"));
    let ahead = now() + 9 * 3600;
    let vendors = Vendors::default();
    let mesa = package("mesa", Some("1_1"), "2_1");
    let looked = UpdatesFound {
        checked_at: ahead,
        packages: Some(Vec::new()),
        apps: Vec::new(),
        problems: Vec::new(),
    };
    for leaves in [
        (|jobs, looked| ReadyUpdates::found(jobs, looked)) as fn(&Jobs, &UpdatesFound) -> _,
        |jobs, looked| ReadyUpdates::settle(jobs, None, &[], looked.checked_at),
    ] {
        leaves(&jobs, &looked).unwrap();
        let found = check_with(&jobs, &vendors, &|| Ok(vec![mesa.clone()])).unwrap();
        let ready = ReadyUpdates::read(&jobs);
        assert_eq!(ready.packages, std::slice::from_ref(&mesa));
        assert_eq!(ready.checked_at, found.checked_at);
        assert!(!ready.is_old_at(now(), 90_000));
    }
}

#[test]
fn progress_answers_when_the_update_changes_or_the_wait_is_over() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::at(dir.path().join("software"));
    let report = progress(&jobs, SoftwareProgressArgs { wait: 100 }).unwrap();
    assert_eq!((report.state, report.job), (JobState::None, None));
    let writer = jobs
        .hold()
        .unwrap()
        .begin::<UpdateResult>(
            JobKind::Update,
            job::NewJob {
                request: job::JobRequest::UpdateEverything {
                    without_snapshot: false,
                },
                title: "Update everything".into(),
                steps: vec![StepName::Look, StepName::Ask],
                update: None,
            },
        )
        .unwrap();
    writer.begin_step(StepName::Look);
    let began = Instant::now();
    let report = progress(&jobs, SoftwareProgressArgs { wait: 1 }).unwrap();
    assert_eq!(report.state, JobState::Looking);
    assert!(began.elapsed() >= Duration::from_secs(1));
    let waiting = {
        let jobs = jobs.clone();
        std::thread::spawn(move || progress(&jobs, SoftwareProgressArgs { wait: 60 }).unwrap())
    };
    std::thread::sleep(Duration::from_millis(100));
    writer.end_step(StepName::Look, StepState::Done);
    writer.begin_step(StepName::Ask);
    let state = waiting.join().unwrap().state;
    assert_eq!(state, JobState::Asking);
    assert_eq!(
        progress(&jobs, SoftwareProgressArgs { wait: 151 }).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
}

#[test]
fn a_report_is_written_as_its_schema_says() {
    let mut rig = Rig::new();
    let (report, _) = rig.update(false);
    let written: Value = serde_json::to_value(report.unwrap()).unwrap();
    assert_eq!(written["state"], "finished");
    assert_eq!(written["job"]["request"]["do"], "update_everything");
    assert_eq!(written["job"]["steps"][4]["step"], "system");
    assert_eq!(written["job"]["result"]["outcome"], "updated");
    assert_eq!(written["job"]["result"]["updated"][0]["kind"], "package");
}

#[test]
fn the_installed_watcher_hears_a_new_list_a_package_and_an_app_that_has_an_update() {
    use crate::vendor_apps::catalog::Machine;
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let jobs = Jobs::at(root.join("software"));
    let machine = Machine::of(root.join("home"));
    let packages = root.join("xbps/pkgdb.plist");
    let record = |app: &str| machine.install_record(app);
    let write = |path: &std::path::Path| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        crowbar_fs::write_private_atomic(path, b"{}").unwrap();
    };
    write(&packages);
    write(&record("zoom"));
    write(&record("codex"));
    let mut watcher = InstalledWatcher::beside(packages.clone(), jobs.clone(), machine.clone()).unwrap();
    let still = |watcher: &mut InstalledWatcher| !watcher.wait(Duration::from_millis(200)).unwrap();
    let settles = |watcher: &mut InstalledWatcher| {
        let until = Instant::now() + Duration::from_secs(20);
        while !still(watcher) {
            assert!(Instant::now() < until, "it goes on with nothing changed");
        }
    };
    let mut hears = |change: &dyn Fn()| {
        settles(&mut watcher);
        change();
        assert!(watcher.wait(Duration::from_secs(20)).unwrap());
    };
    hears(&|| write(&packages));
    let keep = |app: &str, list: &str, status: &str| {
        let mut ready = json!({"checked_at": 1, "complete_at": 1, "settled_at": 0, "packages": [], "apps": []});
        ready[list] = json!([{"name": app, "label": app, "status": status}]);
        fs::create_dir_all(jobs.folder()).unwrap();
        crowbar_fs::write_private_atomic(&jobs.folder().join("ready.json"), ready.to_string().as_bytes()).unwrap();
    };
    for app in ["codex", "zoom"] {
        hears(&|| keep(app, "apps", "available"));
    }
    hears(&|| write(&record("zoom")));
    hears(&|| write(&machine.own_recipe("zoom")));
    let folder = record("zoom").parent().unwrap().to_owned();
    hears(&|| fs::rename(&folder, root.join("aside")).unwrap());
    settles(&mut watcher);
    write(&record("codex"));
    assert!(still(&mut watcher));
    keep("codex", "held", "held");
    settles(&mut watcher);
    write(&record("codex"));
    assert!(watcher.wait(Duration::from_secs(20)).unwrap());
}

fn some_packages() -> impl Strategy<Value = Vec<PendingPackage>> {
    prop::collection::btree_set("[a-d]", 0..4).prop_map(|names| {
        names
            .into_iter()
            .map(|name| package(&name, Some("1_1"), "2_1"))
            .collect()
    })
}

fn some_apps() -> impl Strategy<Value = Vec<VendorAppCheckItem>> {
    let status = prop::sample::select(vec![
        VendorAppCheckStatus::Available,
        VendorAppCheckStatus::UpToDate,
        VendorAppCheckStatus::Unreachable,
        VendorAppCheckStatus::Failed,
        VendorAppCheckStatus::Held,
    ]);
    prop::collection::btree_map("[a-d]", status, 0..4)
        .prop_map(|apps| apps.into_iter().map(|(name, status)| item(&name, status)).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn a_list_says_every_part_in_order_with_one_and(parts in prop::collection::vec("[b-m]{1,4}", 0..6)) {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let said = listed(&parts);
        let split: Vec<&str> = said.split(", ").flat_map(|part| part.split(" and ")).filter(|part| !part.is_empty()).collect();
        prop_assert_eq!(&split, &parts);
        prop_assert_eq!(said.matches(" and ").count(), usize::from(parts.len() > 1));
    }

    #[test]
    fn what_waits_is_each_package_still_at_its_from_and_an_unchanged_list_is_not_written(
        packages in some_packages(),
        moved_on in prop::collection::btree_set("[a-d]", 0..4),
        gone in prop::collection::btree_set("[a-d]", 0..2),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::at(dir.path().join("software"));
        let mut packages = packages;
        packages.push(package("new", None, "1_1"));
        let looked = UpdatesFound { checked_at: 10, packages: Some(packages.clone()), apps: Vec::new(), problems: Vec::new() };
        ReadyUpdates::found(&jobs, &looked).unwrap();
        let installed: HashMap<String, String> = packages.iter().filter(|package| !gone.contains(&package.name)).filter_map(|package| {
            let from = package.from.clone()?;
            Some((package.name.clone(), if moved_on.contains(&package.name) { "3_1".into() } else { from }))
        }).collect();
        let file = jobs.folder().join("ready.json");
        let written = || std::fs::metadata(&file).unwrap().ino();
        let before = written();
        let machine = crate::vendor_apps::catalog::Machine::of(dir.path().into());
        ReadyUpdates::leave_what_waits(&jobs, &installed, &machine, 20).unwrap();
        packages.retain(|package| !moved_on.contains(&package.name) && !gone.contains(&package.name));
        let left = ReadyUpdates::read(&jobs);
        prop_assert_eq!(&left.packages, &packages);
        prop_assert_eq!((left.checked_at, left.settled_at), (10, 0));
        prop_assert_eq!(written() == before, Some(packages) == looked.packages);
    }

    #[test]
    fn what_is_ready_is_what_the_last_answers_said(
        first in (some_packages(), some_apps()),
        second in (prop::option::of(some_packages()), some_apps()),
        moved_on in prop::collection::btree_set("[a-d]", 0..4),
        put in prop::collection::vec("[a-d]", 0..3),
        early in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::at(dir.path().join("software"));
        let found = |checked_at, packages, apps| UpdatesFound { checked_at, packages, apps, problems: Vec::new() };
        ReadyUpdates::found(&jobs, &found(10, Some(first.0.clone()), first.1.clone())).unwrap();
        let installed: HashMap<String, String> = first.0.iter().map(|package| {
            let version = if moved_on.contains(&package.name) { "3_1" } else { "1_1" };
            (package.name.clone(), version.to_string())
        }).collect();
        ReadyUpdates::settle(&jobs, Some(&installed), &put, 20).unwrap();
        let settled = ReadyUpdates::read(&jobs);
        prop_assert!(settled.packages.iter().all(|package| !moved_on.contains(&package.name)));
        prop_assert_eq!(
            settled.packages.len(),
            first.0.iter().filter(|package| !moved_on.contains(&package.name)).count()
        );
        prop_assert!(settled.apps.iter().chain(&settled.held).all(|app| !put.contains(&app.name)));

        let checked_at = if early { 15 } else { 30 };
        ReadyUpdates::found(&jobs, &found(checked_at, second.0.clone(), second.1.clone())).unwrap();
        let ready = ReadyUpdates::read(&jobs);
        if early {
            prop_assert_eq!(ready, settled);
        } else {
            prop_assert_eq!(&ready.packages, second.0.as_ref().unwrap_or(&settled.packages));
            prop_assert_eq!(ready.count(), ready.packages.len() + ready.apps.len());
            for app in &second.1 {
                let is_in = |apps: &[VendorAppCheckItem]| apps.iter().any(|had| had.name == app.name);
                let (waits, is_held) = match app.status {
                    VendorAppCheckStatus::Available => (true, false),
                    VendorAppCheckStatus::Held => (false, true),
                    VendorAppCheckStatus::Unreachable => (is_in(&settled.apps), is_in(&settled.held)),
                    VendorAppCheckStatus::Failed => (false, is_in(&settled.held)),
                    _ => (false, false),
                };
                prop_assert_eq!((is_in(&ready.apps), is_in(&ready.held)), (waits, is_held));
            }
        }
    }
}
