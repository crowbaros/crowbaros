//! One app installed, updated and removed as the `crowbar` command does it for
//! a program that follows it, against a stand-in vendor, a stand-in XBPS, and
//! a stand-in root helper. Nothing of the machine is read or changed.

use super::software_updates::{Machine, says};
use super::vendor_apps_install::Daemon;
use crowbar_actions::job::{AppOutcome, AppResult, Job, JobKind, JobRequest, JobState, Jobs, StepName, StepState};
use crowbar_actions::software::app_job;
use crowbar_actions::vendor_apps::{OWN_STILL_RUN, ROOT_PART_IS_DONE, RUNS_ITS_OLD_VERSION, VendorAppsPort};
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::root_helper::{
    AskRefusal, MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    UpdateStep, UpdateStepState,
};
use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const ICONS: &str = ".local/share/icons/hicolor/256x256/apps";
const SOON: Duration = Duration::from_secs(20);
const WITH_BOTH: &str = "ii mesa-2_1 Drawing\nii nss-3_1 Keys\nii nspr-4_1 Runtime\n";
const NEEDS_TWO: &str = "\n[root]\npackages = [\"nss\", \"nspr\"]\n";

fn home(machine: &Machine, path: &str) -> PathBuf {
    machine.dir.0.join("home").join(path)
}

fn app_file(machine: &Machine, name: &str) -> PathBuf {
    home(machine, ".local/share/crowbaros/apps").join(name)
}

fn added(machine: &Machine) -> Value {
    fs::read(app_file(machine, ".packages.json")).map_or(Value::Null, |text| serde_json::from_slice(&text).unwrap())
}

fn downloads_left(machine: &Machine) -> usize {
    let left = |name: &std::ffi::OsStr| name.to_string_lossy().starts_with(".download-");
    fs::read_dir(app_file(machine, "")).map_or(0, |files| {
        files.filter(|file| left(&file.as_ref().unwrap().file_name())).count()
    })
}

fn jobs(machine: &Machine) -> Jobs {
    machine.jobs()
}

pub(super) fn job(machine: &Machine) -> (Job<AppResult>, JobState) {
    jobs(machine).read(JobKind::App).unwrap().unwrap()
}

fn state_of(job: &Job<AppResult>, name: StepName) -> StepState {
    job.step(name).unwrap().state
}

pub(super) fn start(machine: &Machine, request: &JobRequest) -> Child {
    let mut child = machine
        .command(&["software", "job"])
        .env("CROWBAR_SOFTWARE_JOB", "1")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let line = serde_json::to_string(request).unwrap();
    writeln!(child.stdin.take().unwrap(), "{line}\ngo").unwrap();
    child
}

pub(super) fn finish(machine: &Machine, child: Child) -> AppResult {
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (job, state) = job(machine);
    assert_eq!(state, JobState::Finished);
    job.result.unwrap()
}

fn revision(machine: &Machine, name: &str) -> String {
    let shown = machine.json(&["vendor-apps", "show", name, "--json"]);
    format!("{:x}", Sha256::digest(shown["toml"].as_str().unwrap()))
}

pub(super) fn install(machine: &Machine, name: &str) -> JobRequest {
    JobRequest::Install {
        name: name.into(),
        revision: revision(machine, name),
        release: None,
    }
}

fn answers(machine: &Machine) -> (Receiver<RootRequest>, Sender<Vec<RootReply>>) {
    let (answer, given) = channel::<Vec<RootReply>>();
    let given = Mutex::new(given);
    let asked = machine.root_helper(move |framed| {
        for word in given.lock().unwrap().iter() {
            says(framed, &word);
            if matches!(word.last(), Some(RootReply::Ok { .. } | RootReply::Error { .. })) {
                return;
            }
        }
    });
    (asked, answer)
}

fn act_of(request: RootRequest) -> (String, Value) {
    match request {
        RootRequest::Act {
            act: RootAct::Action { thing, act, args },
            ..
        } => (format!("{thing} {act}"), args),
        other => panic!("not one typed act: {other:?}"),
    }
}

fn done() -> Vec<RootReply> {
    vec![
        RootReply::Running,
        RootReply::Ok {
            result: json!({"exit_code": 0}),
        },
    ]
}

fn is_carried_out(machine: &Machine, answer: &Sender<Vec<RootReply>>, installed: &str) {
    answer.send(vec![RootReply::Running]).unwrap();
    wait_until(machine, |job| !job.can_stop);
    machine.installed(installed);
    answer.send(done()).unwrap();
}

fn begins(step: UpdateStep, app: Option<&str>) -> RootReply {
    RootReply::Step {
        step,
        state: UpdateStepState::Begins,
        app: app.map(str::to_string),
        label: None,
        message: None,
    }
}

fn until_noted(machine: &Machine, expected: &Value) {
    let until = Instant::now() + SOON;
    while added(machine) != *expected {
        assert!(Instant::now() < until, "{}", added(machine));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn until_logged(machine: &Machine, says: &str) {
    let until = Instant::now() + SOON;
    while !jobs(machine).log(JobKind::Update).contains(says) {
        assert!(Instant::now() < until, "nothing says {says}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn a_no() -> Vec<RootReply> {
    vec![RootReply::Error {
        code: RootErrorCode::PermissionDenied,
        message: AskRefusal::Refused.message(),
    }]
}

#[test]
fn an_install_has_its_file_here_and_checked_before_its_one_ask_and_notes_the_packages_it_adds() {
    let machine = Machine::new();
    machine.recipe(
        "needy",
        "\n[app]\nname = \"Needy Tool\"\n\n[root]\npackages = [\"nano\", \"nss\"]\n",
    );
    machine.publish("needy", "1.0");
    let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
    assert_eq!(shown["missing_packages"], json!(["nss"]));
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "needy"));
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(
        request,
        ("software install".into(), json!({"packages": ["nss"], "sync": true}))
    );
    let (asking, state) = job(&machine);
    assert_eq!(state, JobState::Asking);
    assert_eq!(asking.title, "Needy Tool");
    assert!(asking.can_stop);
    assert_eq!(state_of(&asking, StepName::Look), StepState::Done);
    assert_eq!(state_of(&asking, StepName::Download), StepState::Done);
    assert_eq!(downloads_left(&machine), 1);
    assert_eq!(added(&machine), Value::Null);
    assert!(!app_file(&machine, "needy").exists());

    let second = finish_refused(
        &machine,
        &JobRequest::RemovePackages {
            packages: vec!["nano".into()],
        },
    );
    assert!(
        second.contains("Needy Tool is being installed. Try again when it is done."),
        "{second}"
    );

    is_carried_out(&machine, &answer, "ii nano-9_1 Editor\nii nss-3_1 Keys\n");
    let result = finish(&machine, child);
    assert_eq!(result.outcome, AppOutcome::Done, "{result:?}");
    assert!(!job(&machine).0.can_stop);
    assert_eq!(machine.version("needy"), "needy 1.0");
    assert_eq!(added(&machine), json!({"needy": ["nss"]}));
    assert_eq!(downloads_left(&machine), 0);
    assert!(asked.try_recv().is_err(), "one ask");
}

fn finish_refused(machine: &Machine, request: &JobRequest) -> String {
    let out = start(machine, request).wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    let told: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(told["error"]["kind"], "conflict");
    told["error"]["message"].as_str().unwrap().to_string()
}

#[test]
fn an_app_that_needs_nothing_of_root_installs_with_no_ask() {
    let machine = Machine::new();
    machine.recipe("tool", "");
    machine.publish("tool", "1.0");
    let result = finish(&machine, start(&machine, &install(&machine, "tool")));
    assert_eq!(result.outcome, AppOutcome::Done, "{result:?}");
    let (job, _) = job(&machine);
    assert_eq!(state_of(&job, StepName::Ask), StepState::Skipped);
    assert_eq!(state_of(&job, StepName::Install), StepState::Done);
    let download = job.step(StepName::Download).unwrap();
    assert_eq!(download.state, StepState::Done);
}

#[test]
fn a_website_is_added_as_a_job_with_no_ask() {
    let machine = Machine::new();
    let request = shown_website("notes.example.org", None);
    let result = finish(&machine, start(&machine, &request));
    assert_eq!((result.outcome, result.error), (AppOutcome::Done, None));
    let (done, _) = job(&machine);
    assert_eq!(done.title, "Notes");
    for step in [StepName::Look, StepName::Install] {
        assert_eq!(state_of(&done, step), StepState::Done);
    }
    assert!(home(&machine, ".local/share/applications/website-notes.example.org.desktop").is_file());
    let again = finish(&machine, start(&machine, &request));
    assert_eq!(again.outcome, AppOutcome::Failed);
    assert!(again.error.unwrap().message.contains("is this website already"));
}

#[test]
fn a_website_is_added_as_the_person_was_shown_it_with_an_icon_or_none_and_its_site_is_asked_for_nothing() {
    let machine = Machine::new();
    web_app(&machine, "site");
    let png = fs::read(home(&machine, &format!("{ICONS}/site.png"))).unwrap();
    for (host, png, icon) in [
        ("with.example.org", Some(&png), "website-with.example.org"),
        ("without.example.org", None, "applications-internet"),
    ] {
        let request = shown_website(host, png.map(|png| &png[..]));
        let result = finish(&machine, start(&machine, &request));
        assert_eq!((result.outcome, result.error), (AppOutcome::Done, None));
        let name = format!("website-{host}");
        assert_eq!(
            jobs(&machine).log(JobKind::App),
            format!("Notes ({name}) opens in a window of its own and is in the launcher.\n"),
            "nothing is read of the site"
        );
        let entry = home(&machine, &format!(".local/share/applications/{name}.desktop"));
        let entry = fs::read_to_string(entry).unwrap();
        assert!(entry.contains(&format!("\nIcon={icon}\n")), "{entry}");
        assert_eq!(
            fs::read(home(&machine, &format!("{ICONS}/{name}.png"))).ok().as_ref(),
            png
        );
        let JobRequest::AddWebsite { icon, .. } = job(&machine).0.request else {
            panic!("it adds a website");
        };
        assert_eq!(icon, None, "the job's file holds no picture");
    }
    let broken = shown_website("other.example.org", Some(b"no picture"));
    let broken = finish(&machine, start(&machine, &broken));
    assert_eq!(broken.outcome, AppOutcome::Failed);
    assert_eq!(broken.error.unwrap().message, "The icon can't be drawn.");
}

fn shown_website(host: &str, icon: Option<&[u8]>) -> JobRequest {
    JobRequest::AddWebsite {
        address: host.into(),
        name: "Notes".into(),
        icon: icon.map(<[u8]>::to_vec),
    }
}

fn web_app(machine: &Machine, name: &str) {
    let shipped = |extension: &str| machine.dir.0.join(format!("shipped/{name}.{extension}"));
    let recipe = format!("description = \"A site\"\n\n[web]\naddress = \"https://{name}.example/\"\n");
    fs::write(shipped("toml"), recipe).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
    fs::write(shipped("svg"), svg).unwrap();
    let out = machine.run(&["vendor-apps", "install", name]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_web_app_goes_with_the_trash_or_without_whatever_is_not_known_of_another_app_and_holds_none_back() {
    let machine = Machine::new();
    with_data(&machine);
    let show = |name: &str| machine.json(&["vendor-apps", "show", name, "--json"]);
    for (name, arguments) in [("plain", &["--json"][..]), ("trashed", &["--trash", "--json"])] {
        web_app(&machine, name);
        for why in ["trash_error", "removes_packages_error"] {
            assert_eq!(show("tool")[why], Value::Null);
        }
        cannot_be_put_back(&machine, "tool");
        let file = refuse(&machine, "tool");
        let shown = show(name);
        for (key, nothing) in [
            ("trash_error", Value::Null),
            ("removes_packages_error", Value::Null),
            ("missing_packages", json!([])),
            ("removes_packages", json!([])),
            ("keeps", json!([])),
        ] {
            assert_eq!(shown[key], nothing, "{key}");
        }
        let out = machine.run(&[&["vendor-apps", "remove", name][..], arguments].concat());
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success() && !said.contains("not known"), "{said}");
        let removed: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(removed["kept_error"], Value::Null);
        for key in ["kept", "trashed", "removed_packages"] {
            assert_eq!(removed[key], json!([]), "{key}");
        }
        assert!(!app_file(&machine, name).exists());

        machine.recipe("tool", KEEPS);
        assert!(PathBuf::from(file).exists());
        fs::rename(
            home(&machine, ".local/bin/in-the-way"),
            home(&machine, ".local/bin").join(name),
        )
        .unwrap();
        assert_eq!(show("tool")["installed"], true);
    }
}

#[test]
fn a_web_app_that_has_nothing_to_update_is_told_of_beside_one_that_fails_and_in_a_job() {
    let machine = Machine::new();
    with_data(&machine);
    web_app(&machine, "site");
    let told = "site is a website, so there is nothing to update.\n";
    let update = JobRequest::Update { name: "site".into() };
    let result = finish(&machine, start(&machine, &update));
    assert_eq!((result.outcome, result.error), (AppOutcome::Done, None));
    assert_eq!(jobs(&machine).log(JobKind::App), told);

    let file = refuse(&machine, "tool");
    let out = machine.run(&["vendor-apps", "update", "site", "tool"]);
    assert!(!out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), told);
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains(&file), "{said}");
}

#[test]
fn a_web_app_whose_recipe_is_refused_leaves_what_another_app_shares_unknown_and_its_recipe_is_discarded() {
    let machine = Machine::new();
    with_data(&machine);
    web_app(&machine, "site");
    let file = refuse(&machine, "site");
    let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
    assert!(
        shown["trash_error"].as_str().is_some_and(|why| why.contains(&file)),
        "{shown}"
    );
    machine.json(&["vendor-apps", "remove", "site", "--json"]);
    let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
    assert_eq!(shown["trash_error"], Value::Null);

    let icon = machine.dir.0.join("shipped/site.svg");
    let name = "website-notes.example.org";
    let own = |extension: &str| home(&machine, ".config/crowbaros/recipes").join(format!("{name}.{extension}"));
    let add = |trash: bool| {
        let icon = icon.to_str().unwrap();
        let args = [
            "vendor-apps",
            "add-website",
            "notes.example.org",
            "--name",
            "Notes",
            "--icon",
            icon,
        ];
        assert_eq!(machine.json(&[&args[..], &["--json"]].concat())["name"], name);
        if !trash {
            fs::write(own("toml"), "web = [").unwrap();
        }
        let trash = if trash { &["--trash"][..] } else { &[] };
        machine.json(&[&["vendor-apps", "remove", name, "--json"], trash].concat())
    };
    assert_eq!(add(true)["removed_recipe"], json!(own("toml")));
    assert!(!own("toml").exists() && !own("png").exists());
    assert_eq!(add(false)["removed_recipe"], Value::Null);
    assert!(own("toml").exists());
    machine.json(&["vendor-apps", "discard", name, "--json"]);
    assert!(!own("toml").exists() && !own("png").exists());
}

#[test]
fn a_dead_network_a_wrong_file_a_no_and_a_cancel_leave_no_package_and_nothing_of_the_app() {
    for cause in ["dead", "wrong", "no", "cancel"] {
        let machine = Machine::new();
        machine.recipe("needy", NEEDS_TWO);
        machine.publish("needy", "1.0");
        let file = "/download/v1.0/needy.tar.gz".to_string();
        match cause {
            "dead" => drop(machine.vendor.routes.lock().unwrap().remove(&file)),
            "wrong" => drop(machine.vendor.routes.lock().unwrap().insert(file, b"another".to_vec())),
            _ => {}
        }
        let (asked, answer) = answers(&machine);
        let mut child = start(&machine, &install(&machine, "needy"));
        if cause == "cancel" {
            asked.recv_timeout(SOON).unwrap();
            let id = job(&machine).0.id;
            jobs(&machine).cancel(&id).unwrap();
            assert!(!child.wait().unwrap().success());
            assert_eq!(job(&machine).1, JobState::Cancelled);
            drop(answer);
        } else {
            answer.send(a_no()).unwrap();
            let result = finish(&machine, child);
            let expected = if cause == "no" {
                AppOutcome::Refused
            } else {
                AppOutcome::Failed
            };
            assert_eq!(result.outcome, expected, "{cause}: {result:?}");
            assert_eq!(asked.try_recv().is_ok(), cause == "no", "{cause}");
            assert_eq!(downloads_left(&machine), 0, "{cause}");
        }
        assert_eq!(added(&machine), Value::Null, "{cause}");
        assert!(!app_file(&machine, "needy").exists(), "{cause}");
        assert_eq!(
            machine.json(&["vendor-apps", "list", "--json"])["apps"][0]["installed"],
            false
        );
        assert_eq!(
            downloads_left(&machine),
            0,
            "{cause}: what was left goes at the next lock"
        );
    }
}

fn is_an_ask(request: &RootRequest) -> bool {
    !matches!(request, RootRequest::Act { act: RootAct::Action { thing, .. }, .. } if thing == "snapshots")
}

fn ask_for_what_needy_needs(machine: &Machine, updates_everything: bool) -> (Child, Sender<Vec<RootReply>>) {
    let (asked, answer) = answers(machine);
    let child = if updates_everything {
        machine.command(&["software", "update-everything"]).spawn().unwrap()
    } else {
        start(machine, &install(machine, "needy"))
    };
    while !is_an_ask(&asked.recv_timeout(SOON).unwrap()) {}
    (child, answer)
}

fn needy(is_installed: bool) -> Machine {
    let machine = Machine::new();
    machine.installed("ii mesa-2_1 Drawing\n");
    if is_installed {
        machine.install("needy");
    }
    machine.publish("needy", "2.0");
    machine.recipe("needy", NEEDS_TWO);
    machine
}

#[test]
fn a_package_the_person_installs_after_a_cancel_stays_when_the_app_goes() {
    for updates_everything in [false, true] {
        let machine = needy(updates_everything);
        let (mut child, answer) = ask_for_what_needy_needs(&machine, updates_everything);
        let kind = if updates_everything {
            JobKind::Update
        } else {
            JobKind::App
        };
        let (job, _) = jobs(&machine).read::<Value>(kind).unwrap().unwrap();
        jobs(&machine).cancel(&job.id).unwrap();
        child.wait().unwrap();
        drop(answer);
        machine.installed(WITH_BOTH);
        let result = finish(&machine, start(&machine, &install(&machine, "needy")));
        assert_eq!(result.outcome, AppOutcome::Done, "{result:?}");
        let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
        assert_eq!(shown["removes_packages"], json!([]), "{updates_everything}");
        let removed = machine.json(&["vendor-apps", "remove", "needy", "--json"]);
        assert_eq!(removed["removed_packages"], json!([]), "{updates_everything}");
    }
}

#[test]
fn a_run_killed_after_the_yes_forgets_no_package_it_installed() {
    for updates_everything in [false, true] {
        let machine = needy(updates_everything);
        let (mut child, answer) = ask_for_what_needy_needs(&machine, updates_everything);
        answer
            .send(vec![RootReply::Running, begins(UpdateStep::App, Some("needy"))])
            .unwrap();
        until_noted(&machine, &json!({"needy": ["nspr", "nss"]}));
        child.kill().unwrap();
        child.wait().unwrap();
        drop(answer);
        machine.installed("ii mesa-2_1 Drawing\nii nss-3_1 Keys\n");

        let (child, answer) = ask_for_what_needy_needs(&machine, false);
        is_carried_out(&machine, &answer, WITH_BOTH);
        let result = finish(&machine, child);
        assert_eq!(result.outcome, AppOutcome::Done, "{result:?}");
        let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
        assert_eq!(
            shown["removes_packages"],
            json!(["nspr", "nss"]),
            "{updates_everything}"
        );
    }
}

const CANCELS: &str = "SOFTWARE_JOB_TO_CANCEL";

#[test]
fn a_process_that_cancels_a_job() {
    let Ok(id) = std::env::var(CANCELS) else {
        return;
    };
    let answer = app_job::cancel(&Jobs::for_user().unwrap(), &crowbar_vendor_apps::Engine, &id);
    let said = answer.map_or_else(|refused| refused.message, |()| "called off".into());
    println!("\nanswer: {said}");
}

fn cancel_as_the_yes_comes(machine: &Machine, request: &JobRequest, left: impl FnOnce()) -> (String, JobState) {
    cancel_between(machine, request, || (), left)
}

fn cancel_between(
    machine: &Machine,
    request: &JobRequest,
    left_before: impl FnOnce(),
    left: impl FnOnce(),
) -> (String, JobState) {
    let (asked, answer) = answers(machine);
    let mut child = start(machine, request);
    asked.recv_timeout(SOON).unwrap();
    let process = Pid::from_child(&child);
    kill_process(process, Signal::STOP).unwrap();
    waitpid(Some(process), WaitOptions::UNTRACED).unwrap();
    left_before();
    let canceller = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "software_jobs::a_process_that_cancels_a_job", "--nocapture"])
        .env_clear()
        .env("HOME", machine.dir.0.join("home"))
        .env(CANCELS, job(machine).0.id)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let is_told_to_end = || {
        let status = fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap();
        let waiting = status.lines().find_map(|line| line.strip_prefix("ShdPnd:")).unwrap();
        u64::from_str_radix(waiting.trim(), 16).unwrap() & (1 << (Signal::TERM.as_raw() - 1)) != 0
    };
    let until = Instant::now() + SOON;
    while !is_told_to_end() {
        assert!(Instant::now() < until, "the job is never told to end");
        std::thread::sleep(Duration::from_millis(5));
    }
    left();
    kill_process(process, Signal::CONT).unwrap();
    child.wait().unwrap();
    drop(answer);
    let out = String::from_utf8(canceller.wait_with_output().unwrap().stdout).unwrap();
    let said = out.lines().find_map(|line| line.strip_prefix("answer: "));
    (said.unwrap_or_else(|| panic!("{out}")).to_string(), job(machine).1)
}

fn write_that_it_has_begun(machine: &Machine, ask: &str) {
    let file = jobs(machine).folder().join("app.json");
    let mut kept: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    kept["can_stop"] = json!(false);
    for step in kept["steps"].as_array_mut().unwrap() {
        if step["step"] == "ask" {
            step["state"] = json!(ask);
        }
    }
    fs::write(&file, kept.to_string()).unwrap();
}

#[test]
fn a_cancel_that_crosses_the_yes_says_so_and_names_the_packages_of_the_step_under_way() {
    let machine = needy(false);
    let app = install(&machine, "needy");
    let packages = || vec!["tree".to_string(), "jq".to_string()];
    let note = |names: Value| {
        fs::create_dir_all(app_file(&machine, "")).unwrap();
        fs::write(app_file(&machine, ".packages.json"), names.to_string()).unwrap();
    };
    let begins = |ask: &str| write_that_it_has_begun(&machine, ask);
    let cancelled = ("called off".to_string(), JobState::Cancelled);
    let begun = |more: &str| {
        let step = "It had already begun. The step under way is still finished, and nothing after it.";
        (format!("{step}{more}"), JobState::Interrupted)
    };

    assert_eq!(cancel_as_the_yes_comes(&machine, &app, || ()), cancelled);
    let both = json!({"needy": ["nspr", "nss"]});
    let installs = begun(" That step installs these Void packages: nss, nspr.");
    for noted_before in [json!({}), json!({"needy": ["nspr"]})] {
        for with_the_step in [false, true] {
            note(noted_before.clone());
            let left = || {
                note(both.clone());
                if with_the_step {
                    begins("done");
                }
            };
            assert_eq!(cancel_as_the_yes_comes(&machine, &app, left), installs);
        }
        note(noted_before);
        assert_eq!(
            cancel_between(&machine, &app, || note(both.clone()), || ()),
            installs,
            "a note from before the cancel tells of the yes too"
        );
    }
    assert_eq!(
        cancel_as_the_yes_comes(&machine, &app, || ()),
        cancelled,
        "what an earlier install noted tells nothing of this one"
    );
    assert_eq!(cancel_as_the_yes_comes(&machine, &app, || begins("done")), installs);
    assert_eq!(
        cancel_as_the_yes_comes(&machine, &app, || begins("skipped")),
        ("It had already begun, and was cut short.".into(), JobState::Interrupted)
    );
    for (request, does) in [
        (JobRequest::InstallPackages { packages: packages() }, "installs"),
        (JobRequest::RemovePackages { packages: packages() }, "removes"),
    ] {
        assert_eq!(
            cancel_as_the_yes_comes(&machine, &request, || begins("done")),
            begun(&format!(" That step {does} these Void packages: tree, jq."))
        );
    }
}

fn installed_with_what_it_needs(more: &str) -> Machine {
    let machine = needy(false);
    machine.recipe("needy", &format!("{NEEDS_TWO}{more}"));
    let (child, answer) = ask_for_what_needy_needs(&machine, false);
    is_carried_out(&machine, &answer, WITH_BOTH);
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    machine
}

#[test]
fn a_cancel_that_crosses_the_yes_of_a_removal_names_the_packages_its_first_step_takes() {
    let remove = JobRequest::Remove {
        name: "needy".into(),
        trash: false,
    };
    let command = "\n[[root.remove]]\nargv = [\"/usr/bin/true\"]\ncwd = \"/\"\n";
    for (more, names) in [
        ("", " That step removes these Void packages: nspr, nss."),
        (command, ""),
    ] {
        let machine = installed_with_what_it_needs(more);
        let begins = || write_that_it_has_begun(&machine, "done");
        let (said, state) = cancel_as_the_yes_comes(&machine, &remove, begins);
        assert_eq!(state, JobState::Interrupted);
        assert_eq!(
            said,
            format!("It had already begun. The step under way is still finished, and nothing after it.{names}")
        );
        assert_eq!(machine.version("needy"), "needy 2.0");
        let (said, state) = cancel_as_the_yes_comes(&machine, &remove, || ());
        assert_eq!((said.as_str(), state), ("called off", JobState::Cancelled));
    }
}

#[test]
fn a_job_that_says_it_has_begun_has_noted_the_packages_it_adds() {
    let machine = needy(false);
    let (mut child, answer) = ask_for_what_needy_needs(&machine, false);
    answer.send(vec![RootReply::Running]).unwrap();
    wait_until(&machine, |job| !job.can_stop);
    assert_eq!(added(&machine), json!({"needy": ["nspr", "nss"]}));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_app_whose_result_cannot_be_written_is_installed_with_its_packages_noted_and_its_log_says_so() {
    let machine = needy(false);
    let (child, answer) = ask_for_what_needy_needs(&machine, false);
    let file = jobs(&machine).folder().join("app.json");
    fs::rename(&file, machine.dir.0.join("aside")).unwrap();
    fs::create_dir(&file).unwrap();
    answer.send(vec![RootReply::Running]).unwrap();
    until_noted(&machine, &json!({"needy": ["nspr", "nss"]}));
    machine.installed(WITH_BOTH);
    answer.send(done()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(machine.version("needy"), "needy 2.0");
    assert_eq!(added(&machine), json!({"needy": ["nspr", "nss"]}));
    let log = jobs(&machine).log(JobKind::App);
    assert!(log.contains("How this went could not be kept."), "{log}");
    assert!(log.contains("app.json is in the way"), "{log}");
    assert!(jobs(&machine).read::<AppResult>(JobKind::App).unwrap().is_none());

    fs::rename(&file, machine.dir.0.join("folder")).unwrap();
    let again = finish(&machine, start(&machine, &install(&machine, "needy")));
    assert_eq!(again.outcome, AppOutcome::Done, "{again:?}");
}

fn sharing() -> (Machine, Receiver<RootRequest>, Sender<Vec<RootReply>>) {
    let machine = Machine::new();
    for name in ["first", "second"] {
        machine.recipe(name, "\n[root]\npackages = [\"shared\"]\n");
        machine.publish(name, "1.0");
    }
    machine.recipe("third", "\n[root]\npackages = [\"nano\"]\n");
    machine.publish("third", "1.0");
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "first"));
    asked.recv_timeout(SOON).unwrap();
    is_carried_out(&machine, &answer, "ii nano-9_1 Editor\nii shared-1_1 b\n");
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    (machine, asked, answer)
}

fn remove(name: &str) -> JobRequest {
    JobRequest::Remove {
        name: name.into(),
        trash: false,
    }
}

#[test]
fn an_app_that_needs_a_package_a_removal_takes_waits_until_the_removal_is_over_or_cut_short() {
    for is_cut_short in [false, true] {
        let (machine, asked, answer) = sharing();
        let mut child = start(&machine, &remove("first"));
        let request = act_of(asked.recv_timeout(SOON).unwrap());
        assert_eq!(request, ("software remove".into(), json!({"packages": ["shared"]})));
        let out = machine.run(&["vendor-apps", "install", "second"]);
        assert_eq!(out.status.code(), Some(3));
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            said.contains("First is being removed, and shared goes with it. Try again when it is done."),
            "{said}"
        );
        assert!(!app_file(&machine, "second").exists());
        assert!(
            machine.run(&["vendor-apps", "install", "third"]).status.success(),
            "an app that needs none of them goes on"
        );
        if is_cut_short {
            child.kill().unwrap();
            child.wait().unwrap();
            assert!(machine.run(&["vendor-apps", "install", "second"]).status.success());
            let shown = machine.json(&["vendor-apps", "show", "first", "--json"]);
            assert_eq!(shown["removes_packages"], json!([]), "the second app needs it now");
        } else {
            machine.installed("ii nano-9_1 Editor\n");
            answer.send(done()).unwrap();
            assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
            assert_eq!(added(&machine), Value::Null);
            let child = start(&machine, &install(&machine, "second"));
            let request = act_of(asked.recv_timeout(SOON).unwrap());
            assert_eq!(
                request,
                ("software install".into(), json!({"packages": ["shared"], "sync": true}))
            );
            is_carried_out(&machine, &answer, "ii nano-9_1 Editor\nii shared-1_1 b\n");
            assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
        }
        let left = fs::read_dir(app_file(&machine, "")).unwrap();
        let claims = left.filter(|file| {
            let name = file.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with(".claim-")
        });
        assert_eq!(claims.count(), 0);
    }
}

#[test]
fn a_removal_leaves_the_package_that_an_install_which_waits_at_its_ask_needs() {
    let (machine, asked, answer) = sharing();
    machine.recipe("second", "\n[root]\npackages = [\"shared\", \"more\"]\n");
    let child = start(&machine, &install(&machine, "second"));
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(
        request,
        ("software install".into(), json!({"packages": ["more"], "sync": true}))
    );
    let removed = machine.json(&["vendor-apps", "remove", "first", "--json"]);
    assert_eq!(removed["removed_packages"], json!([]));
    assert!(asked.try_recv().is_err());
    assert_eq!(
        added(&machine),
        json!({"second": ["shared"]}),
        "it goes with the app that needs it now"
    );
    is_carried_out(
        &machine,
        &answer,
        "ii nano-9_1 Editor\nii shared-1_1 b\nii more-1_1 c\n",
    );
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert_eq!(added(&machine), json!({"second": ["more", "shared"]}));
}

fn removes(machine: &Machine, name: &str, packages: &[&str], left: &str) {
    let (asked, answer) = answers(machine);
    let child = machine
        .command(&["vendor-apps", "remove", name, "--json"])
        .spawn()
        .unwrap();
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(request, ("software remove".into(), json!({"packages": packages})));
    machine.installed(left);
    answer.send(done()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let removed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(removed["removed_packages"], json!(packages));
}

#[test]
fn an_app_removed_while_its_own_update_waits_takes_its_packages_and_leaves_no_note() {
    for is_allowed in [false, true] {
        let machine = installed_with_what_it_needs("");
        machine.recipe("needy", "\n[root]\npackages = [\"nss\", \"nspr\", \"more\"]\n");
        machine.publish("needy", "3.0");
        let (child, answer) = ask_for_what_needy_needs(&machine, true);
        removes(&machine, "needy", &["nspr", "nss"], "ii mesa-2_1 Drawing\n");
        assert_eq!(added(&machine), Value::Null);
        if is_allowed {
            answer
                .send(vec![
                    RootReply::Running,
                    begins(UpdateStep::App, Some("needy")),
                    RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "more is unpacked\n".into(),
                    },
                ])
                .unwrap();
            until_logged(&machine, "more is unpacked");
            machine.installed("ii mesa-2_1 Drawing\nii more-1_1 c\n");
            let result = json!({"snapshot": "s", "removed_snapshots": [], "apps": [{"name": "needy", "ok": true}], "restart": []});
            answer.send(vec![RootReply::Ok { result }]).unwrap();
        } else {
            answer.send(a_no()).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), is_allowed, "{out:?}");
        assert!(!app_file(&machine, "needy").exists());
        assert_eq!(added(&machine), Value::Null, "{is_allowed}");
    }
}

#[test]
fn an_update_allowed_while_its_app_is_being_removed_leaves_the_app_to_the_removal() {
    for (updates_everything, is_allowed) in [(true, true), (true, false), (false, true), (false, false)] {
        let machine = installed_with_what_it_needs("");
        machine.recipe("needy", "\n[root]\npackages = [\"nss\", \"nspr\", \"more\"]\n");
        machine.publish("needy", "3.0");
        let (asked, answer) = answers(&machine);
        let args: &[&str] = if updates_everything {
            &["software", "update-everything"]
        } else {
            &["vendor-apps", "update", "needy"]
        };
        let update = machine.command(args).spawn().unwrap();
        while !is_an_ask(&asked.recv_timeout(SOON).unwrap()) {}
        let (asked, answer_removal) = answers(&machine);
        let removal = machine.command(&["vendor-apps", "remove", "needy"]).spawn().unwrap();
        let request = act_of(asked.recv_timeout(SOON).unwrap());
        assert_eq!(
            request,
            ("software remove".into(), json!({"packages": ["nspr", "nss"]}))
        );

        answer
            .send(vec![RootReply::Running, begins(UpdateStep::App, Some("needy"))])
            .unwrap();
        until_noted(&machine, &json!({"needy": ["more", "nspr", "nss"]}));
        machine.installed(&format!("{WITH_BOTH}ii more-1_1 c\n"));
        let result = if updates_everything {
            json!({"snapshot": "s", "removed_snapshots": [], "apps": [{"name": "needy", "ok": true}], "restart": []})
        } else {
            json!({"exit_code": 0})
        };
        answer.send(vec![RootReply::Ok { result }]).unwrap();
        let out = update.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(said.contains("needy is being removed, so it is not updated."), "{said}");
        assert_eq!(machine.version("needy"), "needy 2.0");

        if is_allowed {
            machine.installed("ii mesa-2_1 Drawing\nii more-1_1 c\n");
            answer_removal.send(done()).unwrap();
        } else {
            answer_removal.send(a_no()).unwrap();
        }
        let out = removal.wait_with_output().unwrap();
        assert_eq!(out.status.success(), is_allowed, "{out:?}");
        assert_eq!(app_file(&machine, "needy").exists(), !is_allowed);
        let line = if is_allowed {
            Value::Null
        } else {
            json!({"needy": ["more", "nspr", "nss"]})
        };
        assert_eq!(added(&machine), line);
    }
}

#[test]
fn an_update_that_waits_keeps_a_package_for_its_app_only_while_that_app_is_installed() {
    for is_removed in [false, true] {
        let (machine, _asked, _answer) = sharing();
        machine.recipe("second", "");
        assert!(machine.run(&["vendor-apps", "install", "second"]).status.success());
        machine.recipe("second", "\n[root]\npackages = [\"shared\", \"more\"]\n");
        machine.publish("second", "2.0");
        let (child, answer) = ask_for_what_needy_needs(&machine, true);
        if is_removed {
            let out = machine.run(&["vendor-apps", "remove", "second"]);
            assert!(out.status.success(), "{out:?}");
            removes(&machine, "first", &["shared"], "ii nano-9_1 Editor\n");
            assert_eq!(added(&machine), Value::Null);
        } else {
            let removed = machine.json(&["vendor-apps", "remove", "first", "--json"]);
            assert_eq!(removed["removed_packages"], json!([]));
            assert_eq!(added(&machine), json!({"second": ["shared"]}));
        }
        answer.send(a_no()).unwrap();
        child.wait_with_output().unwrap();
    }
}

#[test]
fn an_app_removed_while_it_is_being_installed_again_says_its_packages_stay_for_that_install() {
    for ends in ["yes", "no", "cancel"] {
        let machine = installed_with_what_it_needs("");
        machine.recipe("needy", "\n[root]\npackages = [\"nss\", \"nspr\", \"more\"]\n");
        let (mut child, answer) = ask_for_what_needy_needs(&machine, false);
        let out = machine.run(&["vendor-apps", "remove", "needy"]);
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            said.contains("These Void packages stay, because Needy is being installed: nspr, nss."),
            "{said}"
        );
        assert!(!app_file(&machine, "needy").exists());
        if ends == "yes" {
            is_carried_out(&machine, &answer, &format!("{WITH_BOTH}ii more-1_1 c\n"));
            assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
            assert_eq!(added(&machine), json!({"needy": ["more", "nspr", "nss"]}));
        } else if ends == "cancel" {
            jobs(&machine).cancel(&job(&machine).0.id).unwrap();
            child.wait().unwrap();
            assert_eq!(added(&machine), json!({"needy": ["nspr", "nss"]}));
        } else {
            answer.send(a_no()).unwrap();
            assert_eq!(finish(&machine, child).outcome, AppOutcome::Refused);
            assert_eq!(added(&machine), Value::Null);
        }
    }
}

#[test]
fn an_install_that_fails_names_only_the_packages_it_noted() {
    for is_allowed in [false, true] {
        let machine = needy(false);
        let (child, answer) = ask_for_what_needy_needs(&machine, false);
        machine.installed("ii mesa-2_1 Drawing\nii nss-3_1 Keys\n");
        if is_allowed {
            fs::create_dir_all(home(&machine, ".local/bin")).unwrap();
            fs::write(home(&machine, ".local/bin/needy"), "the person's own").unwrap();
            is_carried_out(&machine, &answer, WITH_BOTH);
        } else {
            answer.send(a_no()).unwrap();
        }
        let message = finish(&machine, child).error.unwrap().message;
        let named = message.split_once("The Void packages installed for it stay: ");
        assert_eq!(
            named.map(|(_, names)| names),
            is_allowed.then_some("nspr."),
            "{message}"
        );
    }
}

#[test]
fn an_app_is_told_which_of_its_packages_went_with_a_removal_that_could_not_know_of_it() {
    let (machine, asked, answer) = sharing();
    machine.recipe("second", "");
    assert!(machine.run(&["vendor-apps", "install", "second"]).status.success());
    let child = start(&machine, &remove("first"));
    asked.recv_timeout(SOON).unwrap();
    machine.recipe("second", "\n[root]\npackages = [\"shared\"]\n");
    machine.installed("ii nano-9_1 Editor\n");
    answer.send(done()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    let log = jobs(&machine).log(JobKind::App);
    assert!(log.contains("Second needs shared, which went with first."), "{log}");

    let (machine, asked, answer) = sharing();
    machine.recipe("second", "\n[root]\npackages = [\"shared\", \"more\"]\n");
    let mut removal = start(&machine, &remove("first"));
    asked.recv_timeout(SOON).unwrap();
    answer.send(vec![RootReply::Running]).unwrap();
    wait_until(&machine, |job| !job.can_stop);
    removal.kill().unwrap();
    removal.wait().unwrap();
    drop(answer);
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "second"));
    asked.recv_timeout(SOON).unwrap();
    is_carried_out(&machine, &answer, "ii nano-9_1 Editor\nii more-1_1 c\n");
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    let log = jobs(&machine).log(JobKind::App);
    assert!(log.contains("Second needs shared, which is not installed."), "{log}");
}

#[test]
fn a_package_the_person_removes_by_name_and_installs_again_stays_when_the_app_goes() {
    for as_a_job in [false, true] {
        let machine = installed_with_what_it_needs("");
        let (asked, answer) = answers(&machine);
        let went = "ii mesa-2_1 Drawing\nii nspr-4_1 Runtime\n";
        if as_a_job {
            let packages = vec!["nss".to_string()];
            let child = start(&machine, &JobRequest::RemovePackages { packages });
            asked.recv_timeout(SOON).unwrap();
            is_carried_out(&machine, &answer, went);
            assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
        } else {
            let child = machine.command(&["software", "remove", "nss"]).spawn().unwrap();
            asked.recv_timeout(SOON).unwrap();
            machine.installed(went);
            let result = json!({"action": "remove", "packages": ["nss"], "exit_code": 0});
            answer.send(vec![RootReply::Running, RootReply::Ok { result }]).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        assert_eq!(added(&machine), json!({"needy": ["nspr"]}));
        machine.installed(WITH_BOTH);
        let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
        assert_eq!(shown["removes_packages"], json!(["nspr"]), "{as_a_job}");
    }
}

#[test]
fn a_package_an_app_brought_stays_when_the_app_goes_once_the_person_installs_it_by_name() {
    let there = "ERROR: Package \\`nss' already installed.";
    let both = json!({"needy": ["nspr", "nss"], "other": ["nss"]});
    let without = json!({"needy": ["nspr"]});
    let cases = [("nss", &without), ("nss-3_1", &without), ("nss-x86_64", &both)];
    for ((asked, left), as_a_job) in cases.into_iter().flat_map(|case| [(case, false), (case, true)]) {
        let machine = installed_with_what_it_needs("");
        machine.installed(&format!("{WITH_BOTH}ii nss-x86_64-1_1 Other\n"));
        machine.program("xbps-install", &format!("echo \"{there}\" >&2"));
        let note = app_file(&machine, ".packages.json");
        fs::write(&note, both.to_string()).unwrap();
        let (_acts, answer) = answers(&machine);
        let installs = |replies: Vec<RootReply>| {
            answer.send(replies).unwrap();
            if as_a_job {
                let packages = vec![asked.to_string()];
                let child = start(&machine, &JobRequest::InstallPackages { packages });
                finish(&machine, child).outcome == AppOutcome::Done
            } else {
                machine.run(&["software", "install", asked]).status.success()
            }
        };
        assert!(!installs(a_no()));
        assert_eq!(added(&machine), both);
        let result = json!({"action": "install", "packages": [asked], "exit_code": 0});
        assert!(installs(vec![RootReply::Running, RootReply::Ok { result }]));
        assert_eq!(added(&machine), *left, "{asked} {as_a_job}");
        let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
        assert_eq!(shown["removes_packages"], left["needy"], "{asked} {as_a_job}");
    }
}

#[test]
fn a_package_the_person_installs_during_the_ask_stays_when_the_app_goes() {
    let machine = needy(false);
    let (child, answer) = ask_for_what_needy_needs(&machine, false);
    machine.installed("ii mesa-2_1 Drawing\nii nss-3_1 Keys\n");
    is_carried_out(&machine, &answer, WITH_BOTH);
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert_eq!(added(&machine), json!({"needy": ["nspr"]}));
}

#[test]
fn a_removal_by_name_leaves_the_note_of_an_install_that_is_under_way() {
    let (machine, asked, answer) = sharing();
    machine.recipe("second", "\n[root]\npackages = [\"more\"]\n");
    let child = start(&machine, &install(&machine, "second"));
    asked.recv_timeout(SOON).unwrap();
    answer.send(vec![RootReply::Running]).unwrap();
    until_noted(&machine, &json!({"first": ["shared"], "second": ["more"]}));
    fs::write(machine.dir.0.join("bin/installed"), "ii mesa-1_1 Drawing\n").unwrap();
    let engine = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "software_jobs::a_process_that_settles", "--nocapture"])
        .env_clear()
        .env("HOME", machine.dir.0.join("home"))
        .env("CROWBAR_XBPS_QUERY", machine.dir.0.join("bin/xbps-query"))
        .env("PATH", format!("{}:/usr/bin:/bin", machine.dir.0.join("bin").display()))
        .env(SETTLES, "yes")
        .status()
        .unwrap();
    assert!(engine.success());
    assert_eq!(added(&machine), json!({"second": ["more"]}));
    machine.installed("ii mesa-1_1 Drawing\nii more-1_1 c\n");
    answer.send(done()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert_eq!(added(&machine), json!({"second": ["more"]}));
}

const SETTLES: &str = "SOFTWARE_NOTES_TO_SETTLE";

#[test]
fn a_process_that_settles() {
    if std::env::var_os(SETTLES).is_some() {
        VendorAppsPort::settle_packages(&crowbar_vendor_apps::Engine, &[]).unwrap();
    }
}

#[test]
fn an_update_of_everything_leaves_a_note_that_cannot_be_read_and_says_so() {
    let machine = needy(true);
    let note = app_file(&machine, ".packages.json");
    fs::write(&note, "{\"gone\": [\"nss\"").unwrap();
    let (child, answer) = ask_for_what_needy_needs(&machine, true);
    answer
        .send(vec![RootReply::Running, begins(UpdateStep::App, Some("needy"))])
        .unwrap();
    until_logged(&machine, "cannot read ~/.local/share/crowbaros/apps/.packages.json");
    machine.installed(WITH_BOTH);
    let result =
        json!({"snapshot": "s", "removed_snapshots": [], "apps": [{"name": "needy", "ok": true}], "restart": []});
    answer.send(vec![RootReply::Ok { result }]).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(machine.version("needy"), "needy 2.0");
    assert_eq!(fs::read_to_string(&note).unwrap(), "{\"gone\": [\"nss\"");
}

#[test]
fn an_update_of_everything_cut_short_before_an_app_s_packages_notes_none_of_them() {
    let machine = needy(true);
    let (mut child, answer) = ask_for_what_needy_needs(&machine, true);
    answer
        .send(vec![RootReply::Running, begins(UpdateStep::Snapshot, None)])
        .unwrap();
    let until = Instant::now() + SOON;
    while state_of(
        &jobs(&machine).read(JobKind::Update).unwrap().unwrap().0,
        StepName::Snapshot,
    ) != StepState::Running
    {
        assert!(Instant::now() < until, "the snapshot never begins");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(added(&machine), Value::Null);
    child.kill().unwrap();
    child.wait().unwrap();
    machine.installed(WITH_BOTH);
    let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
    assert_eq!(shown["removes_packages"], json!([]));
}

#[test]
fn a_note_of_packages_that_cannot_be_read_is_left_as_it_is_and_no_package_goes() {
    for fault in ["broken", "link", "folder", "name"] {
        let machine = installed_with_what_it_needs("");
        let note = app_file(&machine, ".packages.json");
        let was = fs::read(&note).unwrap();
        let elsewhere = machine.dir.0.join("elsewhere.json");
        fs::rename(&note, &elsewhere).unwrap();
        match fault {
            "broken" => fs::write(&note, &was[..was.len() / 2]).unwrap(),
            "link" => symlink(&elsewhere, &note).unwrap(),
            "folder" => fs::create_dir(&note).unwrap(),
            _ => fs::write(&note, r#"{"needy": ["nss", "--force"]}"#).unwrap(),
        }
        let state = |path: &PathBuf| (fs::symlink_metadata(path).unwrap().file_type(), fs::read(path).ok());
        let before = state(&note);
        let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
        assert_eq!(shown["removes_packages"], json!([]), "{fault}");
        let why = shown["removes_packages_error"].as_str().unwrap_or_default();
        assert!(why.contains(".packages.json"), "{fault}: {shown}");

        machine.recipe("plain", "");
        machine.publish("plain", "1.0");
        let out = machine.run(&["vendor-apps", "install", "plain"]);
        assert!(out.status.success() && out.stderr.is_empty(), "{fault}: {out:?}");
        machine.recipe("other", "\n[root]\npackages = [\"more\"]\n");
        machine.publish("other", "1.0");
        let (asked, answer) = answers(&machine);
        let child = start(&machine, &install(&machine, "other"));
        asked.recv_timeout(SOON).unwrap();
        is_carried_out(&machine, &answer, &format!("{WITH_BOTH}ii more-1_1 c\n"));
        assert_eq!(finish(&machine, child).outcome, AppOutcome::Done, "{fault}");
        let log = jobs(&machine).log(JobKind::App);
        let says = "The Void packages installed now stay when Other is removed: ";
        assert_eq!(log.matches(says).count(), 1, "{fault}: {log}");
        assert_eq!(log.matches(".packages.json").count(), 1, "{fault}: {log}");

        let removed = machine.json(&["vendor-apps", "remove", "needy", "--json"]);
        assert_eq!(removed["removed_packages"], json!([]), "{fault}");
        assert!(asked.try_recv().is_err(), "{fault}");
        assert_eq!(state(&note), before, "{fault}");
        let kept: Value = serde_json::from_slice(&fs::read(&elsewhere).unwrap()).unwrap();
        assert_eq!(kept, json!({"needy": ["nspr", "nss"]}), "{fault}");
    }
}

#[test]
fn what_fails_after_the_yes_names_the_packages_that_stay_and_a_removal_later_takes_them() {
    let machine = Machine::new();
    machine.recipe("needy", NEEDS_TWO);
    machine.publish("needy", "1.0");
    let in_the_way = home(&machine, ".local/bin/needy");
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "needy"));
    asked.recv_timeout(SOON).unwrap();
    fs::create_dir_all(in_the_way.parent().unwrap()).unwrap();
    fs::write(&in_the_way, "the person's own").unwrap();
    is_carried_out(&machine, &answer, WITH_BOTH);
    let result = finish(&machine, child);
    assert_eq!(result.outcome, AppOutcome::Failed);
    let message = result.error.unwrap().message;
    assert!(
        message.contains("The Void packages installed for it stay: nss, nspr."),
        "{message}"
    );
    assert_eq!(added(&machine), json!({"needy": ["nspr", "nss"]}));

    fs::rename(&in_the_way, home(&machine, "moved")).unwrap();
    let result = finish(&machine, start(&machine, &install(&machine, "needy")));
    assert_eq!(result.outcome, AppOutcome::Done, "{result:?}");
    assert_eq!(added(&machine), json!({"needy": ["nspr", "nss"]}));

    let remove = JobRequest::Remove {
        name: "needy".into(),
        trash: false,
    };
    let child = start(&machine, &remove);
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(
        request,
        ("software remove".into(), json!({"packages": ["nspr", "nss"]}))
    );
    answer.send(a_no()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Refused);
    assert_eq!(machine.version("needy"), "needy 1.0");

    let child = start(&machine, &remove);
    asked.recv_timeout(SOON).unwrap();
    machine.installed("ii mesa-1_1 Drawing\n");
    answer.send(done()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert!(!app_file(&machine, "needy").exists());
    assert_eq!(added(&machine), Value::Null);
}

#[test]
fn a_removal_leaves_what_base_lists_another_app_names_or_another_package_needs() {
    let machine = Machine::new();
    let everything =
        "ii mesa-1_1 Drawing\nii free-1_1 a\nii shared-1_1 b\nii held-1_1 c\nii lib-1_1 d\nii other-1_1 e\n";
    let packages = "\n[root]\npackages = [\"free\", \"shared\", \"held\", \"lib\", \"mesa\"]\n";
    machine.recipe("first", packages);
    machine.recipe("second", "\n[root]\npackages = [\"shared\"]\n");
    for name in ["first", "second"] {
        machine.publish(name, "1.0");
    }
    machine.installed("ii other-1_1 e\n");
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "first"));
    asked.recv_timeout(SOON).unwrap();
    is_carried_out(&machine, &answer, everything);
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert_eq!(
        finish(&machine, start(&machine, &install(&machine, "second"))).outcome,
        AppOutcome::Done
    );
    let needs = |name: &str, by: &str| fs::write(machine.dir.0.join(format!("bin/needs-{name}")), by).unwrap();
    needs("held", "other-1_1\n");
    needs("lib", "free-1_1\n");

    let shown = machine.json(&["vendor-apps", "show", "first", "--json"]);
    assert_eq!(shown["removes_packages"], json!(["free", "lib"]));
    answer.send(done()).unwrap();
    let removed = machine.json(&["vendor-apps", "remove", "first", "--json"]);
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(
        request,
        ("software remove".into(), json!({"packages": ["free", "lib"]}))
    );
    assert_eq!(removed["removed_packages"], json!(["free", "lib"]));
    assert_eq!(removed["root_acts_ran"], 1);
    assert_eq!(
        added(&machine),
        json!({"second": ["shared"]}),
        "the app that still needs it has it now"
    );

    machine.installed("ii shared-1_1 b\n");
    fs::write(machine.dir.0.join("base-packages"), "").unwrap();
    let removed = machine.json(&["vendor-apps", "remove", "second", "--json"]);
    assert_eq!(
        removed["removed_packages"],
        json!([]),
        "with no list of Base's, none goes"
    );
    assert!(asked.try_recv().is_err());
}

#[test]
fn a_removal_takes_no_package_while_another_app_cannot_be_put_back() {
    let machine = Machine::new();
    machine.recipe("first", "\n[root]\npackages = [\"shared\"]\n");
    machine.recipe("second", "\n[root]\npackages = [\"shared\"]\n");
    machine.publish("first", "1.0");
    machine.publish("second", "1.0");
    machine.installed("ii other-1_1 e\n");
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "first"));
    asked.recv_timeout(SOON).unwrap();
    is_carried_out(&machine, &answer, "ii shared-1_1 b\nii other-1_1 e\n");
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert_eq!(
        finish(&machine, start(&machine, &install(&machine, "second"))).outcome,
        AppOutcome::Done
    );
    cannot_be_put_back(&machine, "second");

    let shown = machine.json(&["vendor-apps", "show", "first", "--json"]);
    let why = shown["removes_packages_error"].as_str().unwrap();
    assert!(why.starts_with("second: what its last install changed"), "{why}");
    assert_eq!(shown["removes_packages"], json!([]));
    answer.send(done()).unwrap();
    let removed = machine.run(&["vendor-apps", "remove", "first"]);
    let said = String::from_utf8_lossy(&removed.stderr);
    assert!(removed.status.success(), "{said}");
    assert!(
        said.contains("the Void packages installed for first stay: second: what its last install changed"),
        "{said}"
    );
    assert!(asked.try_recv().is_err());
}

fn cannot_be_put_back(machine: &Machine, app: &str) {
    let apps = home(machine, ".local/share/crowbaros/apps");
    fs::rename(apps.join(app), apps.join(format!(".backup-{app}"))).unwrap();
    let journal = r#"{"id":"2","entries":[{"path":".local/bin/in-the-way","had":false}]}"#;
    fs::write(apps.join(format!(".journal-{app}.json")), journal).unwrap();
    fs::create_dir_all(home(machine, ".local/bin/in-the-way")).unwrap();
}

fn cannot_be_cleaned_up(machine: &Machine, app: &str) -> PathBuf {
    let record = fs::read(app_file(machine, app).join(".crowbar-install.json")).unwrap();
    let id = &serde_json::from_slice::<Value>(&record).unwrap()["install_id"];
    let journal = json!({"id": id, "entries": [{"path": ".local/bin/old", "had": true}]});
    let file = app_file(machine, &format!(".journal-{app}.json"));
    fs::write(&file, journal.to_string()).unwrap();
    fs::create_dir_all(home(machine, ".local/bin/.old.crowbar-install-backup")).unwrap();
    file
}

#[test]
fn an_app_in_place_whose_old_files_cannot_be_deleted_holds_nothing_of_another_app_back() {
    let machine = installed_with_what_it_needs("\n[remove]\nkeeps = [\".needy\"]\n");
    fs::create_dir_all(home(&machine, ".needy")).unwrap();
    machine.install("other");
    let journal = cannot_be_cleaned_up(&machine, "other");
    let shown = machine.json(&["vendor-apps", "show", "needy", "--json"]);
    assert_eq!(shown["removes_packages"], json!(["nspr", "nss"]), "{shown}");
    assert_eq!(shown["trash_error"], Value::Null);
    let (_asked, answer) = answers(&machine);
    answer.send(done()).unwrap();
    let removed = machine.json(&["vendor-apps", "remove", "needy", "--trash", "--json"]);
    assert_eq!(removed["removed_packages"], json!(["nspr", "nss"]));
    assert_eq!(
        removed["trashed"],
        json!([home(&machine, ".needy").display().to_string()])
    );
    assert_eq!(removed["kept_error"], Value::Null);
    assert!(journal.exists(), "the next run tries again");
}

#[test]
fn a_removal_leaves_what_an_app_that_cannot_be_put_back_may_keep_too() {
    let machine = Machine::new();
    for app in ["first", "second"] {
        machine.recipe(app, "\n[remove]\nkeeps = [\".shared\"]\n");
        machine.publish(app, "1.0");
        assert!(machine.run(&["vendor-apps", "install", app]).status.success());
    }
    fs::create_dir_all(home(&machine, ".shared")).unwrap();
    fs::write(home(&machine, ".shared/file"), "12345").unwrap();
    cannot_be_put_back(&machine, "second");

    let trash_error = || machine.json(&["vendor-apps", "show", "first", "--json"])["trash_error"].clone();
    let why = trash_error().to_string();
    assert!(why.contains("second: what its last install changed"), "{why}");
    let lock = fs::File::open(app_file(&machine, ".lock")).unwrap();
    lock.lock().unwrap();
    assert_eq!(
        trash_error(),
        Value::Null,
        "whoever holds the lock may be installing it"
    );
    drop(lock);
    let refused = machine.run(&["vendor-apps", "remove", "first", "--trash"]);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success());
    assert!(
        said.contains("so nothing goes to the Trash: second: what its last install changed"),
        "{said}"
    );
    assert!(home(&machine, ".local/bin/first").exists());

    let removed = machine.json(&["vendor-apps", "remove", "first", "--json"]);
    let why = removed["kept_error"].as_str().unwrap();
    assert!(why.contains("second: what its last install changed"), "{why}");
    assert!(home(&machine, ".shared/file").exists());
}

const KEEPS: &str = "\n[remove]\nkeeps = [\".config/tool\", \".local/state/tool\", \".tool/settings\"]\n\
                     work = [\".tool/worktrees\"]\nholds = \"settings and sign-in\"\n";

fn with_data(machine: &Machine) {
    machine.recipe("tool", KEEPS);
    machine.publish("tool", "1.0");
    assert!(machine.run(&["vendor-apps", "install", "tool"]).status.success());
    for path in [".config/tool", ".tool/worktrees/work"] {
        fs::create_dir_all(home(machine, path)).unwrap();
        fs::write(home(machine, path).join("file"), "12345").unwrap();
    }
    fs::write(home(machine, ".tool/settings"), "123").unwrap();
}

#[test]
fn the_trash_takes_what_the_app_keeps_and_never_the_person_s_own_work() {
    let machine = Machine::new();
    with_data(&machine);
    let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
    assert_eq!(
        shown["keeps"],
        json!([
            {"path": ".config/tool", "bytes": 5},
            {"path": ".local/state/tool", "bytes": null},
            {"path": ".tool/settings", "bytes": 3}
        ])
    );
    let removed = machine.json(&["vendor-apps", "remove", "tool", "--trash", "--json"]);
    let full = |path: &str| home(&machine, path).display().to_string();
    assert_eq!(
        removed["trashed"],
        json!([full(".config/tool"), full(".tool/settings")])
    );
    assert_eq!(removed["kept"], json!([]));
    assert_eq!(removed["work"], json!([".tool/worktrees"]));
    assert!(!home(&machine, ".config/tool").exists());
    assert!(home(&machine, ".tool/worktrees/work/file").exists());
    let trash = home(&machine, ".local/share/Trash");
    assert_eq!(fs::read_to_string(trash.join("files/tool/file")).unwrap(), "12345");
    assert!(
        fs::read_to_string(trash.join("info/tool.trashinfo"))
            .unwrap()
            .contains("/.config/tool\n")
    );
}

#[test]
fn a_removal_stopped_after_the_yes_leaves_the_app_and_no_note_of_the_packages_that_went() {
    let machine = Machine::new();
    machine.recipe("tool", &format!("{NEEDS_TWO}{KEEPS}"));
    machine.publish("tool", "1.0");
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &install(&machine, "tool"));
    asked.recv_timeout(SOON).unwrap();
    is_carried_out(&machine, &answer, WITH_BOTH);
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    fs::create_dir_all(home(&machine, ".config/tool")).unwrap();
    fs::write(home(&machine, ".config/tool/file"), "12345").unwrap();

    let remove = JobRequest::Remove {
        name: "tool".into(),
        trash: true,
    };
    let child = start(&machine, &remove);
    asked.recv_timeout(SOON).unwrap();
    let mut reader = Command::new("/usr/bin/tail")
        .args(["-f", "/dev/null"])
        .stdin(fs::File::open(home(&machine, ".config/tool/file")).unwrap())
        .spawn()
        .unwrap();
    machine.installed("ii mesa-1_1 Drawing\n");
    answer.send(done()).unwrap();
    let result = finish(&machine, child);
    reader.kill().unwrap();
    reader.wait().unwrap();
    let message = result.error.unwrap().message;
    assert!(message.ends_with(ROOT_PART_IS_DONE), "{message}");
    assert_eq!(machine.version("tool"), "tool 1.0");
    assert!(home(&machine, ".config/tool/file").exists());
    assert_eq!(added(&machine), Value::Null);
}

#[test]
fn what_another_installed_app_uses_never_goes_to_the_trash() {
    let machine = Machine::new();
    let keeps = |paths: &str| format!("\n[remove]\nkeeps = [{paths}]\nholds = \"settings\"\n");
    machine.recipe("one", &keeps("\".shared-app\", \".one/deep\", \".mine\""));
    machine.recipe("two", &keeps("\".shared-app\", \".one\""));
    for name in ["one", "two"] {
        machine.publish(name, "1.0");
        assert!(machine.run(&["vendor-apps", "install", name]).status.success());
    }
    for path in [".shared-app", ".one/deep", ".mine"] {
        fs::create_dir_all(home(&machine, path)).unwrap();
        fs::write(home(&machine, path).join("file"), "12345").unwrap();
    }
    let used = |path: &str| json!({"path": path, "bytes": 5, "used_by": ["two"]});
    let shown = machine.json(&["vendor-apps", "show", "one", "--json"]);
    assert_eq!(
        shown["keeps"],
        json!([used(".shared-app"), used(".one/deep"), {"path": ".mine", "bytes": 5}])
    );

    let record = app_file(&machine, "two/.crowbar-install.json");
    let was = fs::read(&record).unwrap();
    fs::write(&record, "{").unwrap();
    let out = machine.run(&["vendor-apps", "remove", "one", "--trash"]);
    assert!(!out.status.success());
    assert_eq!(machine.version("one"), "one 1.0");
    fs::write(&record, was).unwrap();
    machine.recipe("two", "");

    let out = machine.run(&["vendor-apps", "remove", "one", "--trash"]);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("~/.shared-app stays: Two uses it too."), "{said}");
    assert!(!said.contains("rm -r"), "{said}");
    assert!(home(&machine, ".shared-app/file").exists() && home(&machine, ".one/deep/file").exists());
    assert!(!home(&machine, ".mine").exists());

    let removed = machine.json(&["vendor-apps", "remove", "two", "--trash", "--json"]);
    assert_eq!(removed["trashed"], json!([]), "its recipe keeps nothing now");
}

fn refuse(machine: &Machine, name: &str) -> String {
    let file = machine.dir.0.join(format!("shipped/{name}.toml"));
    fs::write(&file, "keeps = [").unwrap();
    file.display().to_string()
}

fn edit_record(machine: &Machine, name: &str, edit: impl FnOnce(&mut Value)) {
    let file = app_file(machine, name).join(".crowbar-install.json");
    let mut record = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    edit(&mut record);
    fs::write(&file, record.to_string()).unwrap();
}

#[test]
fn a_recipe_that_cannot_be_read_lets_nothing_of_the_app_or_of_what_it_may_share_go() {
    for refused in ["tool", "other"] {
        for with_the_trash in [true, false] {
            let machine = Machine::new();
            machine.recipe(
                "tool",
                &format!("{NEEDS_TWO}\n[remove]\nkeeps = [\".tool\"]\nholds = \"settings\"\n"),
            );
            machine.recipe("other", "\n[root]\npackages = [\"nano\"]\n");
            for name in ["tool", "other"] {
                machine.publish(name, "1.0");
            }
            let (asked, answer) = answers(&machine);
            let child = start(&machine, &install(&machine, "tool"));
            asked.recv_timeout(SOON).unwrap();
            is_carried_out(&machine, &answer, &format!("{WITH_BOTH}ii nano-9_1 Editor\n"));
            assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
            assert!(machine.run(&["vendor-apps", "install", "other"]).status.success());
            edit_record(&machine, "other", |record| {
                record.as_object_mut().unwrap().remove("packages").unwrap();
            });
            let work = home(&machine, ".tool/worktrees/work");
            fs::create_dir_all(work.parent().unwrap()).unwrap();
            fs::write(&work, "12345").unwrap();

            let file = refuse(&machine, refused);
            let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
            assert_eq!(shown["removes_packages"], json!([]), "{refused}");
            for why in ["trash_error", "removes_packages_error"] {
                assert!(
                    shown[why].as_str().is_some_and(|why| why.contains(&file)),
                    "{why}: {shown}"
                );
            }
            let text = machine.run(&["vendor-apps", "show", "tool"]).stdout;
            let text = String::from_utf8(text).unwrap();
            for key in ["trash-error: ", "removes-packages-error: "] {
                let line = text.lines().find_map(|line| line.strip_prefix(key));
                assert!(line.is_some_and(|why| why.contains(&file)), "{key}: {text}");
            }

            if with_the_trash {
                let out = machine.run(&["vendor-apps", "remove", "tool", "--trash"]);
                assert!(!out.status.success());
                let said = String::from_utf8_lossy(&out.stderr).into_owned();
                assert!(
                    said.contains("so nothing goes to the Trash") && said.contains(&file),
                    "{said}"
                );
                assert_eq!(machine.version("tool"), "tool 1.0");
                assert_eq!(added(&machine), json!({"tool": ["nspr", "nss"]}));
            } else {
                let removed = machine.json(&["vendor-apps", "remove", "tool", "--json"]);
                assert_eq!(removed["removed_packages"], json!([]), "{refused}");
                let why = removed["kept_error"].as_str().unwrap_or_default();
                assert!(why.contains(&file), "{removed}");
                assert_eq!(added(&machine), Value::Null);
            }
            assert!(work.exists());
            assert!(asked.try_recv().is_err(), "{refused}: nothing is asked for");
        }
    }
}

#[test]
fn a_removal_that_does_not_know_what_the_app_alone_uses_gives_no_command_to_delete_it() {
    for (refused, says) in [
        (None, None),
        (
            Some("tool"),
            Some("Whether what Tool (tool) keeps is its alone is not known"),
        ),
        (Some("other"), Some("Whether what Tool keeps is its alone is not known")),
    ] {
        let machine = Machine::new();
        with_data(&machine);
        machine.install("other");
        let file = refused.map(|name| refuse(&machine, name));
        let out = machine.run(&["vendor-apps", "remove", "tool"]);
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8(out.stdout).unwrap();
        assert!(said.contains("  ~/.config/tool  5 bytes"), "{said}");
        assert_eq!(said.contains("rm -r"), refused.is_none(), "{said}");
        let warned = String::from_utf8(out.stderr).unwrap();
        for part in [says, file.as_deref()].into_iter().flatten() {
            assert!(warned.contains(part), "{warned}");
        }
        assert!(home(&machine, ".config/tool/file").exists());
    }
}

#[test]
fn a_removal_names_no_program_to_stop_in_a_path_that_may_not_be_the_app_s_alone() {
    for refused in [None, Some("other"), Some("tool")] {
        for as_json in [false, true] {
            let machine = Machine::new();
            machine.recipe("tool", "\n[remove]\nkeeps = [\".tool\", \".shared\"]\n");
            machine.recipe("other", "\n[remove]\nkeeps = [\".shared\"]\n");
            for name in ["tool", "other"] {
                machine.publish(name, "1.0");
                assert!(machine.run(&["vendor-apps", "install", name]).status.success());
            }
            let _shared = Daemon::start_under(&home(&machine, ".shared"));
            let kept = Daemon::start_under(&home(&machine, ".tool"));
            let in_the_app = Daemon::start_under(&app_file(&machine, "tool"));
            let file = refused.map(|name| refuse(&machine, name));
            let mut own = vec![in_the_app.pid];
            if refused.is_none() {
                own.push(kept.pid);
            }
            own.sort_unstable();

            if as_json {
                let removed = machine.json(&["vendor-apps", "remove", "tool", "--json"]);
                let running = removed["still_running"].as_array().unwrap();
                let running: Vec<u64> = running.iter().map(|one| one["pid"].as_u64().unwrap()).collect();
                assert_eq!(
                    running,
                    own.iter().map(|pid| u64::from(*pid)).collect::<Vec<_>>(),
                    "{removed}"
                );
                assert_eq!(removed["kept_error"].is_string(), refused.is_some(), "{removed}");
            } else {
                let out = machine.run(&["vendor-apps", "remove", "tool"]);
                assert!(out.status.success(), "{out:?}");
                let said = String::from_utf8(out.stdout).unwrap();
                let pids: Vec<String> = own.iter().map(u32::to_string).collect();
                assert!(
                    said.contains(&format!("To stop them: kill {}\n", pids.join(" "))),
                    "{said}"
                );
                assert!(!said.contains(".shared/packages"), "{said}");
                let warned = String::from_utf8(out.stderr).unwrap();
                assert!(file.is_none_or(|file| warned.contains(&file)), "{warned}");
            }
        }
    }
}

#[test]
fn a_path_of_a_record_that_no_recipe_may_name_lets_nothing_go_to_the_trash() {
    let edits = [
        (
            "tool",
            "removal",
            json!({"keeps": [".tool"], "work": ["./.tool/worktrees"]}),
        ),
        ("tool", "removal", json!({"keeps": [".config/tool", ".tool/../.ssh"]})),
        ("other", "removal", json!({"keeps": [".config//tool"]})),
        ("other", "removal", json!({"work": ["./.config/tool"]})),
        ("other", "removal", json!({"keeps": [".local/share/Trash"]})),
        ("other", "creates", json!([".local/./state/tool"])),
    ];
    for (name, key, value) in edits {
        let machine = Machine::new();
        with_data(&machine);
        machine.install("other");
        for app in ["tool", "other"] {
            let recipe = machine.dir.0.join(format!("shipped/{app}.toml"));
            fs::rename(&recipe, machine.dir.0.join(app)).unwrap();
        }
        edit_record(&machine, name, |record| record[key] = value);
        let file = format!("apps/{name}/.crowbar-install.json");
        let out = machine.run(&["vendor-apps", "remove", "tool", "--trash"]);
        assert!(!out.status.success(), "{out:?}");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains(&file), "{said}");
        assert_eq!(machine.version("tool"), "tool 1.0");
        assert!(home(&machine, ".config/tool/file").exists());
        let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
        assert!(
            shown["trash_error"].as_str().is_some_and(|why| why.contains(&file)),
            "{shown}"
        );
    }
}

#[test]
fn a_trash_that_is_no_folder_or_meets_what_the_app_keeps_is_refused_before_the_removal_begins() {
    let trash = ".local/share/Trash";
    for place in [trash, ".local/share/Trash/files", ".local/share/Trash/info"] {
        let machine = Machine::new();
        with_data(&machine);
        fs::create_dir_all(home(&machine, place).parent().unwrap()).unwrap();
        fs::write(home(&machine, place), "a file").unwrap();
        let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
        assert!(shown["trash_error"].is_string(), "{shown}");
        let out = machine.run(&["vendor-apps", "remove", "tool", "--trash"]);
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains(&format!("{place} is not a folder")), "{said}");
        assert_eq!(machine.version("tool"), "tool 1.0");
        assert!(home(&machine, ".config/tool/file").exists());
    }
    for data in [".config/tool", ".config/tool/data"] {
        let machine = Machine::new();
        with_data(&machine);
        fs::create_dir_all(home(&machine, data)).unwrap();
        let out = machine
            .command(&["vendor-apps", "remove", "tool", "--trash"])
            .env("XDG_DATA_HOME", home(&machine, data))
            .output()
            .unwrap();
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains("~/.config/tool holds the Trash"), "{said}");
        assert_eq!(machine.version("tool"), "tool 1.0");
    }
}

#[test]
fn a_job_names_the_thread_whose_control_group_it_is_in_whatever_the_environment_says() {
    let machine = Machine::new();
    machine.recipe("tool", "");
    machine.publish("tool", "1.0");
    let group = machine.dir.0.join("cgroup");
    let thread = "0::/crowbar-lever/threads/t-0123456789ab\n";
    for (lines, named, expected) in [
        (thread, None, Some("t-0123456789ab")),
        (thread, Some("t-another"), Some("t-0123456789ab")),
        (thread, Some("not a name"), Some("t-0123456789ab")),
        ("0::/person\n", Some("t-another"), Some("t-another")),
        ("0::/person\n", Some("not a name"), None),
        ("0::/person\n", None, None),
    ] {
        fs::write(&group, lines).unwrap();
        let request = serde_json::to_string(&JobRequest::Update { name: "tool".into() }).unwrap();
        let mut command = machine.command(&["software", "job"]);
        command
            .env("CROWBAR_SOFTWARE_JOB", "1")
            .env("CROWBAR_TEST_CGROUP", &group)
            .stdin(Stdio::piped());
        if let Some(named) = named {
            command.env("CROWBAR_THREAD_ID", named);
        }
        let mut child = command.spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "{request}\ngo").unwrap();
        finish(&machine, child);
        assert_eq!(job(&machine).0.thread.as_deref(), expected, "{lines} {named:?}");
    }
}

#[test]
fn an_app_whose_data_could_not_go_leaves_the_updates_that_wait_and_a_trash_that_is_a_link_stops_the_removal() {
    let machine = Machine::new();
    with_data(&machine);
    machine.publish("tool", "2.0");
    let waits = || {
        let ready = fs::read(home(&machine, ".local/state/crowbaros/software/ready.json")).unwrap();
        let ready: Value = serde_json::from_slice(&ready).unwrap();
        ready["apps"].as_array().unwrap().len()
    };
    machine.json(&["software", "check", "--json"]);
    assert_eq!(waits(), 1);
    let remove = JobRequest::Remove {
        name: "tool".into(),
        trash: true,
    };
    let trash = home(&machine, ".local/share/Trash");
    symlink(machine.dir.0.join("bin"), &trash).unwrap();
    let result = finish(&machine, start(&machine, &remove));
    assert_eq!(result.outcome, AppOutcome::Failed);
    let message = result.error.unwrap().message;
    assert!(message.starts_with("The Trash cannot be used:"), "{message}");
    assert_eq!(machine.version("tool"), "tool 1.0");
    assert_eq!(waits(), 1);

    fs::rename(&trash, home(&machine, "elsewhere")).unwrap();
    let closed = home(&machine, ".config");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o555)).unwrap();
    let result = finish(&machine, start(&machine, &remove));
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.outcome, AppOutcome::Failed);
    let message = result.error.unwrap().message;
    assert!(message.starts_with("Tool is removed. Its settings"), "{message}");
    assert!(!app_file(&machine, "tool").exists());
    assert_eq!(waits(), 0);
}

const IS_IN_USE: &str = "SOFTWARE_APP_IN_USE";

#[test]
fn a_process_that_says_what_is_in_use() {
    if let Ok(app) = std::env::var(IS_IN_USE) {
        let in_use = crowbar_vendor_apps::in_use(&app).unwrap();
        println!("\nin use: {}", json!([in_use.running, in_use.trash_waits_for]));
    }
}

fn in_use(machine: &Machine, app: &str) -> Value {
    let asks = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "software_jobs::a_process_that_says_what_is_in_use",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", machine.dir.0.join("home"))
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", machine.dir.0.join("shipped"))
        .env(IS_IN_USE, app)
        .output()
        .unwrap();
    let out = String::from_utf8(asks.stdout).unwrap();
    let said = out.lines().find_map(|line| line.strip_prefix("in use: "));
    serde_json::from_str(said.unwrap_or_else(|| panic!("{out}"))).unwrap()
}

#[test]
fn what_is_in_use_is_told_as_the_whole_answer_tells_it_and_starts_nothing_of_the_app() {
    let machine = Machine::new();
    with_data(&machine);
    let program = fs::canonicalize(home(&machine, ".local/bin/tool")).unwrap();
    let (own, started) = (program.with_file_name("sleep"), home(&machine, "started"));
    let counts = format!("#!/bin/sh\necho >> {}\necho tool 1.0\n", started.display());
    let written = Command::new("/bin/sh")
        .args(["-c", "cp /usr/bin/sleep \"$0\" && printf %s \"$1\" > \"$2\""])
        .args([own.as_os_str(), counts.as_ref(), program.as_os_str()])
        .status();
    assert!(written.unwrap().success());
    let mut own = Command::new(own).arg("600").spawn().unwrap();
    let mut other = Command::new("/usr/bin/tail")
        .args(["-f", "/dev/null"])
        .stdin(fs::File::open(home(&machine, ".config/tool/file")).unwrap())
        .spawn()
        .unwrap();
    let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
    let starts = || fs::read(&started).unwrap().len();
    let before = starts();
    let told = in_use(&machine, "tool");
    let after = starts();
    for child in [&mut own, &mut other] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert_eq!(told, json!([shown["running"], shown["trash_waits_for"]]));
    let pids = |of: &Value| -> Vec<u64> {
        of.as_array()
            .unwrap()
            .iter()
            .filter_map(|one| one["pid"].as_u64())
            .collect()
    };
    assert_eq!(pids(&told[0]), [u64::from(own.id())]);
    let mut both = [own.id(), other.id()].map(u64::from);
    both.sort_unstable();
    assert_eq!(pids(&told[1]), both);
    assert!(before > 0);
    assert_eq!(after, before);
    assert_eq!(in_use(&machine, "tool"), json!([[], []]));
}

#[test]
fn the_trash_is_refused_with_nothing_removed_while_a_program_uses_the_app_s_folders() {
    let machine = Machine::new();
    with_data(&machine);
    let mut reader = Command::new("/usr/bin/tail")
        .args(["-f", "/dev/null"])
        .stdin(fs::File::open(home(&machine, ".config/tool/file")).unwrap())
        .spawn()
        .unwrap();
    let show = || machine.json(&["vendor-apps", "show", "tool", "--json"]);
    let waits_for = json!([{"pid": reader.id(), "command": "/usr/bin/tail -f /dev/null"}]);
    assert_eq!(show()["trash_waits_for"], waits_for);
    let out = machine.run(&["vendor-apps", "remove", "tool", "--trash"]);
    reader.kill().unwrap();
    reader.wait().unwrap();
    assert_eq!(show().get("trash_waits_for"), None);
    assert_eq!(out.status.code(), Some(3));
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        said.contains("Close Tool first, so nothing writes to its folder."),
        "{said}"
    );
    assert!(said.contains("tail -f /dev/null"), "{said}");
    assert_eq!(machine.version("tool"), "tool 1.0");
    assert!(home(&machine, ".config/tool/file").exists());
    machine.json(&["vendor-apps", "remove", "tool", "--trash", "--json"]);
}

#[test]
fn a_link_on_the_way_to_what_the_app_keeps_stops_the_removal_before_it_begins() {
    let machine = Machine::new();
    with_data(&machine);
    let shared = machine.dir.0.join("shared");
    fs::rename(home(&machine, ".config"), &shared).unwrap();
    symlink(&shared, home(&machine, ".config")).unwrap();
    let out = machine.run(&["vendor-apps", "remove", "tool", "--trash"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("is a symbolic link"));
    assert_eq!(machine.version("tool"), "tool 1.0");
    assert!(shared.join("tool/file").exists());
}

#[test]
fn a_recipe_that_names_nothing_to_keep_offers_nothing_and_the_step_before_removal_still_runs() {
    let machine = Machine::new();
    let stop = "before = [\"tool\", \"stop\"]\n";
    machine.recipe(
        "tool",
        &format!("\n[remove]\n{stop}keeps = [\".tool\"]\nholds = \"settings\"\n"),
    );
    let script = b"#!/bin/sh\n[ \"$1\" = stop ] && : > \"$HOME/stopped\"\necho 'tool 1.0'\n";
    machine.vendor.publish_github(
        "example/tool",
        "v1.0",
        "tool.tar.gz",
        super::vendor_apps_actions::tarball("tool", script),
    );
    assert!(machine.run(&["vendor-apps", "install", "tool"]).status.success());
    fs::create_dir_all(home(&machine, ".tool/worktrees")).unwrap();
    machine.recipe("tool", "");
    assert_eq!(
        machine.json(&["vendor-apps", "show", "tool", "--json"])["keeps"],
        json!([])
    );
    let removed = machine.json(&["vendor-apps", "remove", "tool", "--trash", "--json"]);
    assert_eq!((&removed["kept"], &removed["trashed"]), (&json!([]), &json!([])));
    assert!(home(&machine, "stopped").exists());
    assert!(home(&machine, ".tool/worktrees").exists());
}

#[test]
fn reading_the_apps_does_not_wait_for_an_install() {
    let machine = Machine::new();
    machine.install("tool");
    let lock = fs::File::open(app_file(&machine, ".lock")).unwrap();
    lock.lock().unwrap();
    for act in [&["list"][..], &["show", "tool"]] {
        let args = [&["vendor-apps"][..], act].concat();
        let mut child = machine.command(&args).spawn().unwrap();
        let until = Instant::now() + SOON;
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > until {
                child.kill().unwrap();
                panic!("{act:?} waits for the lock");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).contains("tool 1.0"));
    }
}

#[test]
fn an_install_of_a_recipe_that_changed_since_it_was_read_is_refused() {
    let machine = Machine::new();
    machine.recipe("tool", "");
    machine.publish("tool", "1.0");
    let read = revision(&machine, "tool");
    machine.recipe("tool", "\n[app]\nname = \"Another\"\n");
    let out = machine.run(&["vendor-apps", "install", "tool", "--revision", &read]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("changed"));
    let now = revision(&machine, "tool").to_uppercase();
    for words in [["tool", "--revision", &now], ["--revision", &now, "tool"]] {
        let out = machine.run(&[&["vendor-apps", "install"][..], &words].concat());
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn the_latest_release_and_its_size_are_looked_up_only_when_asked_for() {
    let machine = Machine::new();
    machine.recipe("tool", "");
    machine.publish("tool", "1.0");
    let size = machine.vendor.routes.lock().unwrap()["/download/v1.0/tool.tar.gz"].len();
    let shown = machine.json(&["vendor-apps", "show", "tool", "--json"]);
    assert_eq!((&shown["latest"], &shown["latest_error"]), (&Value::Null, &Value::Null));
    let shown = machine.json(&["vendor-apps", "show", "tool", "--release", "--json"]);
    assert_eq!(shown["latest"]["release"], "v1.0");
    assert_eq!(shown["latest"]["bytes"], size);
    assert!(!shown["latest"]["checksum_source"].as_str().unwrap().is_empty());
    machine.vendor.routes.lock().unwrap().clear();
    let shown = machine.json(&["vendor-apps", "show", "tool", "--release", "--json"]);
    assert_eq!(shown["latest"], Value::Null);
    assert!(shown["latest_error"].as_str().unwrap().contains("404"), "{shown}");
}

#[test]
fn only_a_recipe_of_the_person_s_own_that_is_not_installed_is_discarded_with_its_icon() {
    let machine = Machine::new();
    let own = |file: &str| home(&machine, ".config/crowbaros/recipes").join(file);
    machine.recipe("shipped", "");
    machine.own_recipe("mine", "");
    machine.own_recipe("shipped", "\n[app]\nname = \"Mine now\"\n");
    machine.publish("mine", "1.0");
    fs::write(own("mine.svg"), "<svg/>").unwrap();
    assert!(machine.run(&["vendor-apps", "install", "mine"]).status.success());
    assert_eq!(machine.run(&["vendor-apps", "discard", "mine"]).status.code(), Some(3));
    let written = fs::read_to_string(own("mine.toml")).unwrap();
    machine.json(&["vendor-apps", "remove", "mine", "--json"]);
    let discarded = machine.json(&["vendor-apps", "discard", "mine", "--json"]);
    assert_eq!(discarded, json!({"name": "mine", "path": own("mine.toml")}));
    assert!(!own("mine.toml").exists() && !own("mine.svg").exists());
    let trashed = |file: &str| home(&machine, ".local/share/Trash/files").join(file);
    assert_eq!(fs::read_to_string(trashed("mine.svg")).unwrap(), "<svg/>");
    assert_eq!(fs::read_to_string(trashed("mine.toml")).unwrap(), written);

    machine.json(&["vendor-apps", "discard", "shipped", "--json"]);
    let shown = machine.json(&["vendor-apps", "show", "shipped", "--json"]);
    assert_eq!(
        (&shown["source"], &shown["title"]),
        (&json!("shipped"), &json!("Shipped"))
    );
    for name in ["shipped", "mine", "../mine"] {
        assert_eq!(
            machine.run(&["vendor-apps", "discard", name]).status.code(),
            Some(2),
            "{name}"
        );
    }
    assert!(machine.dir.0.join("shipped/shipped.toml").exists());
}

#[test]
fn void_packages_come_and_go_by_name_as_a_job_that_shows_how_far_they_are() {
    let machine = Machine::new();
    let packages = || vec!["tree".to_string(), "jq".to_string()];
    let (asked, answer) = answers(&machine);
    let child = start(&machine, &JobRequest::InstallPackages { packages: packages() });
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(
        request,
        (
            "software install".into(),
            json!({"packages": ["tree", "jq"], "sync": true})
        )
    );
    assert_eq!(job(&machine).0.title, "tree, jq");
    let output = |text: &str| RootReply::Output {
        stream: OutputStream::Stdout,
        text: text.into(),
    };
    answer
        .send(vec![RootReply::Running, output("[*] Downloading packages\n")])
        .unwrap();
    wait_until(&machine, |job| {
        state_of(job, StepName::Download) == StepState::Running && !job.can_stop
    });
    let id = job(&machine).0.id;
    assert!(jobs(&machine).cancel(&id).is_err(), "past the yes it goes on");
    answer
        .send(vec![output(
            "tree-1_1.x86_64.xbps: 1000B [avg rate: 1000B/s]\n[*] Collecting package files\ntree-1_1: configuring ...\n",
        )])
        .unwrap();
    wait_until(&machine, |job| state_of(job, StepName::Install) == StepState::Running);
    answer.send(done()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    let (installed, _) = job(&machine);
    let far = |name| installed.step(name).map(|step| (step.done, step.total)).unwrap();
    assert_eq!(far(StepName::Install), (Some(1), Some(2)));
    assert!(
        jobs(&machine)
            .log(JobKind::App)
            .contains("[*] Collecting package files")
    );

    let child = start(&machine, &JobRequest::RemovePackages { packages: packages() });
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(request, ("software remove".into(), json!({"packages": ["tree", "jq"]})));
    answer.send(done()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    assert_eq!(state_of(&job(&machine).0, StepName::Remove), StepState::Done);
}

fn wait_until(machine: &Machine, ready: impl Fn(&Job<AppResult>) -> bool) {
    let until = Instant::now() + SOON;
    while !ready(&job(machine).0) {
        assert!(Instant::now() < until, "{:?}", job(machine).0.steps);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_failed_update_tried_again_as_a_job_leaves_the_list_of_failures_and_what_waits() {
    let machine = Machine::new();
    machine.installed("ii mesa-2_1 Drawing\n");
    machine.install("tool");
    machine.publish("tool", "2.0");
    let file = "/download/v2.0/tool.tar.gz".to_string();
    let right = machine
        .vendor
        .routes
        .lock()
        .unwrap()
        .insert(file.clone(), b"broken".to_vec())
        .unwrap();
    machine.json(&["software", "check", "--json"]);
    let report = machine.json(&["software", "update-everything", "--json"]);
    assert_eq!(report["job"]["result"]["failed"][0]["name"], "tool");
    let update = JobRequest::Update { name: "tool".into() };
    let result = finish(&machine, start(&machine, &update));
    assert_eq!(result.outcome, AppOutcome::Failed);
    machine.vendor.routes.lock().unwrap().insert(file, right);
    assert_eq!(finish(&machine, start(&machine, &update)).outcome, AppOutcome::Done);
    assert_eq!(machine.version("tool"), "tool 2.0");
    let steps: Vec<_> = job(&machine).0.steps.iter().map(|step| step.state).collect();
    let done = StepState::Done;
    assert_eq!(steps, [done, done, StepState::Skipped, done]);
    let report = machine.json(&["software", "progress", "--json"]);
    assert_eq!(report["job"]["result"]["failed"], json!([]));
    assert_eq!(report["job"]["result"]["updated"][0]["name"], "tool");
    let ready = fs::read(home(&machine, ".local/state/crowbaros/software/ready.json")).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&ready).unwrap()["apps"], json!([]));
}

#[test]
fn an_app_that_is_running_is_shown_so_and_its_update_and_removal_say_that_it_still_runs() {
    let machine = Machine::new();
    machine.install("tool");
    let running = || machine.json(&["vendor-apps", "show", "tool", "--json"])["running"].clone();
    let log = |request: &JobRequest| {
        let result = finish(&machine, start(&machine, request));
        assert_eq!(result.outcome, AppOutcome::Done, "{result:?}");
        jobs(&machine).log(JobKind::App)
    };
    let update = JobRequest::Update { name: "tool".into() };
    let remove = JobRequest::Remove {
        name: "tool".into(),
        trash: false,
    };
    let says = |log: &str, what: &str| log.lines().any(|line| line.strip_suffix(what) == Some("tool"));

    assert_eq!(running(), Value::Null);
    machine.publish("tool", "2.0");
    assert!(!says(&log(&update), RUNS_ITS_OLD_VERSION));

    let daemon = Daemon::start_under(&app_file(&machine, "tool"));
    assert_eq!(running()[0]["pid"], daemon.pid);
    machine.publish("tool", "3.0");
    let updated = log(&update);
    assert!(says(&updated, RUNS_ITS_OLD_VERSION), "{updated}");
    assert_eq!(machine.version("tool"), "tool 3.0");
    drop(daemon);

    let _daemon = Daemon::start_under(&app_file(&machine, "tool"));
    let removed = log(&remove);
    assert!(says(&removed, OWN_STILL_RUN), "{removed}");
    assert!(!app_file(&machine, "tool").exists());
}

#[test]
fn an_update_of_everything_notes_the_packages_it_adds_for_an_app() {
    let machine = Machine::new();
    machine.installed("ii mesa-2_1 Drawing\n");
    machine.install("needy");
    machine.publish("needy", "2.0");
    machine.recipe("needy", NEEDS_TWO);
    let (asked, answer) = answers(&machine);
    let child = machine
        .command(&["software", "update-everything", "--json"])
        .spawn()
        .unwrap();
    for _ in 0..2 {
        asked.recv_timeout(SOON).unwrap();
    }
    assert_eq!(added(&machine), Value::Null);
    answer
        .send(vec![RootReply::Running, begins(UpdateStep::App, Some("needy"))])
        .unwrap();
    until_noted(&machine, &json!({"needy": ["nspr", "nss"]}));
    machine.installed("ii mesa-2_1 Drawing\nii nss-3_1 Keys\n");
    let result =
        json!({"snapshot": "s", "removed_snapshots": [], "apps": [{"name": "needy", "ok": true}], "restart": []});
    answer.send(vec![RootReply::Ok { result }]).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(added(&machine), json!({"needy": ["nss"]}));
}

fn held_at_its_ask_as(machine: &Machine, name: &str, packages: &str) -> (Child, FramedStream) {
    let socket = machine.dir.0.join(format!("rh-{name}"));
    let listener = UnixListener::bind(&socket).unwrap();
    machine.recipe(name, &format!("\n[root]\npackages = {packages}\n"));
    machine.publish(name, "1.0");
    let child = machine
        .command(&["vendor-apps", "install", name])
        .env("CROWBAR_ROOT_HELPER_SOCKET", &socket)
        .spawn()
        .unwrap();
    let mut framed = FramedStream::from_stream(listener.accept().unwrap().0, MAX_REQUEST_FRAME);
    let soon = Instant::now() + SOON;
    framed.handshake_before(PROTOCOL_VERSION, soon).unwrap();
    let _: RootRequest = framed.read_frame_before(soon).unwrap();
    (child, framed)
}

#[test]
fn an_update_of_everything_cleans_up_no_package_that_an_app_has_noted_or_an_install_under_way_needs() {
    for is_unknown in [false, true] {
        let machine = Machine::new();
        machine.installed("ii mesa-1_1 Drawing\nii held-1_1 a\nii shared-1_1 b\nii loose-1_1 c\n");
        machine.install("needy");
        machine.publish("needy", "2.0");
        machine.recipe("needy", NEEDS_TWO);
        machine.install("noted");
        let note = app_file(&machine, ".packages.json");
        fs::write(&note, r#"{"noted": ["shared"]}"#).unwrap();
        fs::write(
            machine.dir.0.join("bin/unneeded"),
            "held-1_1\nshared-1_1\nloose-1_1\nnss-3_1\nnspr-4_1\n",
        )
        .unwrap();
        let (mut waits, _ask) = held_at_its_ask_as(&machine, "other", "[\"held\", \"more\"]");
        web_app(&machine, "site");

        let (tell, turns) = channel();
        let (go, may_go) = channel::<()>();
        let steps = Mutex::new((tell, may_go));
        let asked = machine.root_helper(move |framed| {
            let steps = steps.lock().unwrap();
            says(framed, &[RootReply::Running, begins(UpdateStep::App, Some("needy"))]);
            steps.1.recv().unwrap();
            let packages = ["held", "loose", "nspr", "nss", "shared"].map(String::from).to_vec();
            let restart = Vec::new();
            says(framed, &[RootReply::YourTurn { restart, packages }]);
            let turn: Value = framed.read_frame_before(Instant::now() + SOON).unwrap();
            steps.0.send(turn).unwrap();
            steps.1.recv().unwrap();
            let result = json!({
                "snapshot": "s", "removed_snapshots": [], "system": {"ok": true},
                "apps": [{"name": "needy", "ok": true}], "restart": [],
                "clean_up": {"kernels": [], "packages": ["loose"], "downloads": 0, "bytes": 1, "problems": []}
            });
            says(framed, &[RootReply::Ok { result }]);
        });
        let child = machine
            .command(&["software", "update-everything", "--json"])
            .spawn()
            .unwrap();
        until_noted(&machine, &json!({"needy": ["nspr", "nss"], "noted": ["shared"]}));
        let more = "ii nss-3_1 Keys\nii nspr-4_1 Runtime\nii held-1_1 a\nii shared-1_1 b\n";
        machine.installed(&format!("ii mesa-2_1 Drawing\nii loose-1_1 c\n{more}"));
        if is_unknown {
            fs::write(&note, "{").unwrap();
        }
        go.send(()).unwrap();
        let turn = turns.recv_timeout(SOON).unwrap();
        assert_eq!(machine.version("needy"), "needy 2.0", "the apps are in place by then");
        machine.installed(&format!("ii mesa-2_1 Drawing\n{more}"));
        go.send(()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let problems = report["job"]["result"]["cleaned"]["problems"].to_string();
        if is_unknown {
            assert_eq!(turn["keep"], json!(["held", "loose", "nspr", "nss", "shared"]));
            assert!(problems.contains(".packages.json"), "{problems}");
        } else {
            assert_eq!(turn["keep"], json!(["held", "nspr", "nss", "shared"]));
            assert_eq!(problems, "[]");
            assert_eq!(added(&machine), json!({"needy": ["nspr", "nss"], "noted": ["shared"]}));
        }
        let request = asked.try_iter().last().map(act_of).unwrap();
        assert_eq!(
            request.1["clean_up"],
            json!({"keep": ["held", "nspr", "nss", "shared"]})
        );
        waits.kill().unwrap();
        waits.wait().unwrap();
    }
}

#[test]
fn a_job_marks_a_package_that_is_there_already_as_chosen_beside_one_it_installs() {
    let machine = Machine::new();
    machine.program(
        "xbps-install",
        "[ \"$*\" = '-M -n -- nano tree' ] || exit 9\necho \"ERROR: Package \\`nano' already installed.\" >&2\n\
         echo 'tree-1_1 install x86_64 https://repo.example.org 4000 1000'",
    );
    let (asked, answer) = answers(&machine);
    let packages = vec!["nano".to_string(), "tree".to_string()];
    let child = start(&machine, &JobRequest::InstallPackages { packages });
    answer.send(done()).unwrap();
    assert_eq!(finish(&machine, child).outcome, AppOutcome::Done);
    let request = act_of(asked.recv_timeout(SOON).unwrap());
    assert_eq!(
        request,
        (
            "software install".into(),
            json!({"packages": ["nano", "tree"], "sync": true})
        )
    );
}

#[test]
fn the_command_a_job_runs_as_is_no_action_and_refuses_anyone_but_its_starter() {
    let machine = Machine::new();
    assert_eq!(machine.run(&["software", "job"]).status.code(), Some(2));
    assert_eq!(machine.run(&["describe", "software", "job"]).status.code(), Some(2));
}
