// SPDX-License-Identifier: MIT

use super::*;
use crate::plan::{INTERVAL, SHORTEST};
use serde_json::{Value, json};
use std::fs;

const START: u64 = 1_000_000_000;
const UP: u64 = 9_000_000;

struct Rig {
    home: tempfile::TempDir,
    service: Service,
}

fn mesa_as_it_was() -> Result<HashMap<String, String>, ActionError> {
    Ok(HashMap::from([("mesa".into(), "1_1".into())]))
}

fn mesa_updated() -> Result<HashMap<String, String>, ActionError> {
    Ok(HashMap::from([("mesa".into(), "2_1".into())]))
}

fn routes(gateway: &str) -> Routes {
    Routes::from([("eth0".to_string(), gateway.to_string())])
}

fn mesa() -> Value {
    json!({"name": "mesa", "action": "update", "from": "1_1", "to": "2_1", "download": 1, "size": 1})
}

fn gone() -> Value {
    json!({"name": "zoom", "label": "Zoom", "status": "unreachable", "message": "404"})
}

fn zoom() -> Value {
    json!({"name": "zoom", "label": "Zoom", "status": "available", "release": "v2"})
}

impl Rig {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let up = home.path().join("up");
        let service = Service {
            jobs: Jobs::of(home.path()),
            machine: Machine::of(home.path().into()),
            installed: mesa_as_it_was,
            uptime: Box::new(move || fs::read_to_string(&up).unwrap().trim().parse().unwrap()),
            plan: Plan::default(),
            changed: true,
        };
        fs::create_dir_all(service.jobs.folder()).unwrap();
        let rig = Self { home, service };
        rig.another_process_writes_the_command("exit 9");
        rig.has_been_up(UP);
        rig
    }

    fn another_process_writes_the_command(&self, does: &str) {
        let asked = self.home.path().join("asked");
        let script = self.home.path().join("script");
        fs::write(
            &script,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n{does}\n", asked.display()),
        )
        .unwrap();
        let installed = Command::new("install")
            .arg("-m755")
            .arg(&script)
            .arg(self.crowbar())
            .status();
        assert!(installed.unwrap().success());
    }

    fn a_look_finds(&self, checked_at: u64, packages: &Value, apps: &Value, problems: &Value) {
        let found = json!({"checked_at": checked_at, "packages": packages, "apps": apps, "problems": problems});
        let is_whole = serde_json::from_value::<UpdatesFound>(found.clone())
            .unwrap()
            .out_of_reach()
            .is_none();
        let complete_at = if is_whole { checked_at } else { 0 };
        self.keep(checked_at, complete_at, packages, apps, ".next");
        let ready = self.service.jobs.folder().join("ready.json");
        self.another_process_writes_the_command(&format!("cp '{0}.next' '{0}'\necho '{found}'", ready.display()));
    }

    fn keep(&self, checked_at: u64, complete_at: u64, packages: &Value, apps: &Value, suffix: &str) {
        let packages = if packages.is_null() { &json!([]) } else { packages };
        let ready = json!({
            "checked_at": checked_at, "complete_at": complete_at, "settled_at": 0,
            "packages": packages, "apps": apps,
        });
        let file = self.service.jobs.folder().join(format!("ready.json{suffix}"));
        fs::write(file, ready.to_string()).unwrap();
    }

    fn has_been_up(&self, seconds: u64) {
        fs::write(self.home.path().join("up"), seconds.to_string()).unwrap();
    }

    fn crowbar(&self) -> PathBuf {
        self.home.path().join("crowbar")
    }

    fn look(&mut self, now: u64) {
        self.look_on("1", now);
    }

    fn look_on(&mut self, gateway: &str, now: u64) {
        self.has_been_up(UP + now - START);
        self.service.look(&self.crowbar(), now, routes(gateway));
    }

    fn asked(&self) -> Vec<String> {
        fs::read_to_string(self.home.path().join("asked"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn ready(&self) -> usize {
        ReadyUpdates::read(&self.service.jobs).count()
    }
}

#[test]
fn an_app_whose_own_recipe_is_saved_after_the_look_waits_no_more() {
    let mut rig = Rig::new();
    rig.keep(START, START, &json!([mesa()]), &json!([zoom()]), "");
    let record = rig.service.machine.install_record("zoom");
    let recipe = rig.service.machine.own_recipe("zoom");
    for (file, written, ready) in [
        (&record, START - 9, 2),
        (&recipe, START - 9, 2),
        (&recipe, START + 1, 1),
    ] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "{}").unwrap();
        let written = UNIX_EPOCH + Duration::from_secs(written);
        fs::File::open(file).unwrap().set_modified(written).unwrap();
        rig.service.changed = true;
        rig.look(START + 2);
        assert_eq!(rig.ready(), ready, "{}", file.display());
    }
    assert_eq!(rig.asked(), [""; 0]);
}

#[test]
fn a_check_looks_at_void_and_the_vendors_every_six_hours_and_installs_nothing() {
    let mut rig = Rig::new();
    rig.a_look_finds(START, &json!([mesa()]), &json!([]), &json!([]));
    rig.look(START);
    assert_eq!(rig.ready(), 1);
    for later in [1, INTERVAL - 1] {
        rig.look(START + later);
    }
    assert_eq!(rig.asked(), ["software check --json"]);
    rig.look(START + INTERVAL);
    assert_eq!(rig.asked(), ["software check --json"; 2]);
}

#[test]
fn a_look_somebody_else_took_puts_the_next_check_off() {
    let mut rig = Rig::new();
    rig.keep(START, START, &json!([mesa()]), &json!([]), "");
    rig.look(START + INTERVAL - 1);
    assert_eq!(rig.asked(), [""; 0]);
    rig.keep(START + 60, START, &json!([mesa()]), &json!([]), "");
    rig.look(START + INTERVAL);
    assert_eq!(rig.asked().len(), 1);
}

#[test]
fn a_whole_look_after_a_check_that_failed_puts_the_next_one_off_too() {
    for one_side_answered in [false, true] {
        let mut rig = Rig::new();
        if one_side_answered {
            rig.a_look_finds(START, &json!([mesa()]), &json!([gone()]), &json!([]));
        }
        rig.look(START);
        rig.keep(START + 30, 0, &json!([mesa()]), &json!([]), "");
        rig.look(START + SHORTEST);
        assert_eq!(rig.asked().len(), 2);
        let looked = START + SHORTEST + 30;
        rig.keep(looked, looked, &json!([]), &json!([]), "");
        for later in [SHORTEST, INTERVAL - 1] {
            rig.look(looked + later);
        }
        assert_eq!(rig.asked().len(), 2);
        rig.look(looked + INTERVAL);
        assert_eq!(rig.asked().len(), 3);
    }
}

#[test]
fn a_check_that_took_long_to_fail_is_made_again_only_after_the_whole_wait() {
    let mut rig = Rig::new();
    let up = rig.home.path().join("up");
    rig.another_process_writes_the_command(&format!("echo {} > '{}'; exit 9", UP + 300, up.display()));
    rig.look(START);
    for (later, asked) in [(301, 1), (300 + SHORTEST - 1, 1), (300 + SHORTEST, 2)] {
        rig.look(START + later);
        assert_eq!(rig.asked().len(), asked, "{later}");
    }
}

#[test]
fn a_start_of_the_machine_since_the_last_check_makes_one_soon() {
    let mut rig = Rig::new();
    rig.keep(START, START, &json!([]), &json!([]), "");
    rig.a_look_finds(START + 900, &json!([mesa()]), &json!([]), &json!([]));
    let look = |rig: &mut Rig, up, now| {
        rig.has_been_up(up);
        rig.service.look(&rig.crowbar(), now, routes("1"));
    };
    look(&mut rig, 1000, START + 900);
    assert_eq!((rig.asked().len(), rig.ready()), (0, 0));
    look(&mut rig, 300, START + 900);
    look(&mut rig, 360, START + 960);
    assert_eq!((rig.asked().len(), rig.ready()), (1, 1));
}

#[test]
fn a_check_that_did_not_reach_both_sides_is_made_again() {
    let no_void = json!([{"source": "void", "message": "503"}]);
    for (packages, apps, problems) in [
        (json!(null), json!([zoom()]), no_void),
        (json!([]), json!([gone()]), json!([])),
    ] {
        let mut rig = Rig::new();
        rig.a_look_finds(START, &packages, &apps, &problems);
        rig.look(START);
        rig.look(START + SHORTEST - 1);
        assert_eq!(rig.asked().len(), 1);
        rig.look(START + SHORTEST);
        assert_eq!(rig.asked().len(), 2);
        rig.look_on("2", START + 2 * SHORTEST - 1);
        assert_eq!(rig.asked().len(), 2);
        rig.look_on("2", START + 2 * SHORTEST);
        assert_eq!(rig.asked().len(), 3);
    }
}

#[test]
fn a_side_that_never_answers_does_not_have_the_other_asked_all_day() {
    let mut rig = Rig::new();
    rig.a_look_finds(START, &json!([mesa()]), &json!([gone()]), &json!([]));
    let day = 24 * 60;
    for minute in 0..day {
        rig.look(START + minute * 60);
    }
    assert_eq!(rig.asked().len(), 12);
    rig.look_on("2", START + day * 60);
    assert_eq!(rig.asked().len(), 13);
}

#[test]
fn a_check_that_fails_shows_nothing_new_and_keeps_what_was_ready() {
    let mut rig = Rig::new();
    rig.keep(START, START, &json!([mesa()]), &json!([]), "");
    let now = START + INTERVAL;
    for fails in ["echo 'no network' >&2; exit 4", "echo 'not json'"] {
        rig.another_process_writes_the_command(fails);
        rig.service.plan = Plan::default();
        rig.look(now);
        assert_eq!(rig.ready(), 1);
        rig.look(now + SHORTEST);
    }
    assert_eq!(rig.asked().len(), 4);
    let error = check(Path::new("/nonexistent/crowbar"), CHECK_TIME).unwrap_err();
    assert!(error.contains("could not start"), "{error}");
}

#[test]
fn a_check_that_takes_too_long_ends_with_its_process_group() {
    let rig = Rig::new();
    let started = rig.home.path().join("started");
    rig.another_process_writes_the_command(&format!("sleep 600 &\necho $! > '{}'\nwait", started.display()));
    let error = check(&rig.crowbar(), Duration::from_secs(2)).unwrap_err();
    assert!(error.contains("longer than 2 s"), "{error}");
    let started = fs::read_to_string(started).unwrap();
    let is_over =
        || fs::read_to_string(format!("/proc/{}/stat", started.trim())).map_or(true, |stat| stat.contains(") Z "));
    let give_up_at = Instant::now() + Duration::from_secs(20);
    while !is_over() {
        assert!(Instant::now() < give_up_at, "{started} still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_app_updated_while_nobody_watched_is_taken_out_before_the_next_check() {
    let mut rig = Rig::new();
    let looked = now() - INTERVAL - 3600;
    let record = rig.service.machine.install_record("zoom");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, "{}").unwrap();
    rig.keep(looked, looked, &json!([]), &json!([zoom()]), "");
    let ready = rig.service.jobs.folder().join("ready.json");
    let at = now() + 1;
    let found = json!({"checked_at": at, "packages": [], "apps": [gone()], "problems": []});
    rig.another_process_writes_the_command(&format!(
        "sed -i 's/\"checked_at\":[0-9]*/\"checked_at\":{at}/' '{}'\necho '{found}'",
        ready.display()
    ));
    rig.look(at);
    assert_eq!((rig.asked().len(), rig.ready()), (1, 0));
    assert_eq!(ReadyUpdates::read(&rig.service.jobs).checked_at, at);
}

#[test]
fn an_update_by_any_program_is_taken_out_with_no_other_check() {
    let mut rig = Rig::new();
    let looked = now() - 3600;
    let record = rig.service.machine.install_record("zoom");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, "{}").unwrap();
    let long_ago = UNIX_EPOCH + Duration::from_secs(looked - 3600);
    let installed_at = |at| fs::File::open(&record).unwrap().set_modified(at).unwrap();
    installed_at(long_ago);
    rig.keep(looked, looked, &json!([mesa()]), &json!([zoom()]), "");
    let look = |rig: &mut Rig| {
        rig.service.changed = true;
        rig.look(now());
        rig.ready()
    };
    assert_eq!(look(&mut rig), 2);
    rig.service.installed = mesa_updated;
    assert_eq!(look(&mut rig), 1);
    installed_at(SystemTime::now() + Duration::from_secs(9 * 3600));
    assert_eq!(look(&mut rig), 1);
    installed_at(SystemTime::now());
    assert_eq!(look(&mut rig), 0);
    assert_eq!(rig.asked(), [""; 0]);
}

#[test]
fn the_service_waits_while_an_update_of_everything_runs() {
    use crowbar_actions::job::{JobKind, JobRequest, NewJob, StepName};
    let mut rig = Rig::new();
    let update = NewJob {
        request: JobRequest::UpdateEverything {
            without_snapshot: false,
        },
        title: "Update everything".into(),
        steps: vec![StepName::Look],
        update: None,
    };
    let running = rig
        .service
        .jobs
        .hold()
        .unwrap()
        .begin::<Value>(JobKind::Update, update)
        .unwrap();
    rig.look(START);
    assert_eq!(rig.asked(), [""; 0]);
    drop(running);
    let give_up_at = Instant::now() + Duration::from_secs(20);
    while rig.asked().is_empty() && Instant::now() < give_up_at {
        rig.look(START);
    }
    assert_eq!(rig.asked().len(), 1);
}
