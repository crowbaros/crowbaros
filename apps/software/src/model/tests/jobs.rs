// SPDX-License-Identifier: MIT

use crate::model::item::ItemId;
use crate::model::job::{Doing, How, JobView, view};
use crate::model::page::{Panel, page};
use crate::model::shelf::{Loaded, Reading};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{AppResult, Job, JobState};
use crowbar_actions::vendor_apps::ROOT_PART_IS_DONE;
use serde_json::json;

fn job(changes: &serde_json::Value) -> Job<AppResult> {
    let mut job = json!({
        "id": "1-1", "request": {"do": "remove", "name": "first", "trash": false}, "title": "First",
        "boot": "b", "started_at": 1, "can_stop": false, "seen": false, "steps": [], "result": null
    });
    for (key, value) in changes.as_object().unwrap() {
        job[key] = value.clone();
    }
    serde_json::from_value(job).unwrap()
}

fn ended(outcome: &str, error: Option<ActionError>, log: &str) -> JobView {
    let result = json!({"finished_at": 2, "outcome": outcome, "error": error});
    view(&job(&json!({"result": result})), JobState::Finished, log).unwrap()
}

fn result(shown: &JobView) -> Option<Panel> {
    let mut shelf = super::SMALL.1.clone();
    let mut item = shelf.item(&super::app("obsidian")).unwrap();
    item.id = shown.item.clone();
    shelf.catalog.push(item.clone());
    shelf.take(Reading::Job {
        app: Some(shown.clone()),
        updating: None,
    });
    page(&item, &Loaded::Loading, &shelf).panels.into_iter().next()
}

#[test]
fn a_download_says_how_far_it_is_and_can_be_called_off() {
    let steps = json!([
        {"step": "look", "state": "done"},
        {"step": "download", "state": "running", "done": 62, "total": 100},
        {"step": "ask", "state": "waiting"}
    ]);
    let request = json!({"do": "install", "name": "spotify", "revision": "0"});
    let changes = json!({"title": "Spotify", "request": request, "can_stop": true, "steps": steps});
    let shown = view(&job(&changes), JobState::Running, "").unwrap();
    assert_eq!(
        (shown.doing, shown.stage, shown.percent),
        (Doing::Install, "Downloading", Some(62))
    );
    assert_eq!(shown.title(), "Installing Spotify");
    assert_eq!(shown.item, ItemId::App("spotify".into()));
    assert!(shown.can_stop);
    assert_eq!(result(&shown), None);
}

#[test]
fn a_job_that_is_done_tells_only_of_another_app_that_lost_a_package() {
    let done = ended("done", None, "Removed first.\ncrowbar vendor-apps: something else\n");
    assert_eq!(result(&done), None);
    let line = "crowbar vendor-apps: Second needs shared, which went with first. Install Second again to have it back.";
    let told = result(&ended("done", None, &format!("Removed first.\n{line}\n"))).unwrap();
    assert_eq!(told.title, "First is removed");
    assert_eq!(told.words, line.trim_start_matches("crowbar vendor-apps: "));
    assert!(told.is_alert);
}

#[test]
fn an_app_that_still_runs_is_named_once_it_is_updated_or_removed_and_no_process_is() {
    let removed = "Removed ~/.local/share/crowbaros/apps/first.\nfirst's own processes still run:\n  7  first --serve\nTo stop them: kill 7\n";
    let told = result(&ended("done", None, removed)).unwrap();
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        ("First is removed", "First keeps running until you close it or restart.")
    );
    let request = json!({"do": "update", "name": "first"});
    let ended = json!({"finished_at": 2, "outcome": "done"});
    let done = job(&json!({"request": request, "result": ended}));
    let old = "first still runs its old version. Close it and open it again to use the new one.\n";
    let told = result(&view(&done, JobState::Finished, old).unwrap()).unwrap();
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        (
            "First is updated",
            "First is still running its old version. Close it and open it again to use the new one."
        )
    );
    for of_another in [removed.replace("first's", "second's"), format!("  {old}")] {
        assert_eq!(result(&view(&done, JobState::Finished, &of_another).unwrap()), None);
    }
}

#[test]
fn a_removal_refused_after_the_yes_says_that_some_of_what_the_app_needs_is_gone() {
    let words = |message: &str| {
        let message = format!("{message} {ROOT_PART_IS_DONE}");
        let error = ActionError::corrupt_state(message);
        result(&ended("failed", Some(error), "")).unwrap().words
    };
    assert_eq!(
        words(WHOSE),
        "Some of what it needs is gone already. Its settings and data can't go to the Trash. It isn't known whether another app uses them too. Remove it without moving them."
    );
    assert_eq!(
        words("Close First first, so nothing writes to its folder."),
        "Some of what it needs is gone already. Close First first, so nothing writes to its folder."
    );
}

const WHOSE: &str =
    "Whether what First keeps is its alone is not known: the record ~/.local/share/x is not followed: no";

#[test]
fn what_an_app_leaves_is_not_called_its_own_while_nobody_can_say_whose_it_is() {
    let told = result(&ended("done", None, &format!("crowbar vendor-apps: {WHOSE}\n"))).unwrap();
    assert_eq!(told.title, "First is removed");
    assert_eq!(
        told.words,
        "Its settings and data stay in your home folder. It isn't known whether another app uses them too."
    );
    let failed = result(&ended("failed", Some(ActionError::corrupt_state(WHOSE)), "")).unwrap();
    assert_eq!(failed.title, "First wasn't removed");
    assert_eq!(
        failed.words,
        "Its settings and data can't go to the Trash. It isn't known whether another app uses them too. Remove it without moving them."
    );
}

#[test]
fn an_install_refused_for_a_package_that_is_going_says_so_beside_install() {
    let why = "First is being removed, and shared goes with it. Try again when it is done.";
    let mut shown = ended("failed", Some(ActionError::conflict(why)), "");
    shown.doing = Doing::Install;
    let told = result(&shown).unwrap();
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        ("First wasn't installed", why)
    );
}

#[test]
fn a_job_that_failed_says_why_without_an_address() {
    let failed = |message: &str| result(&ended("failed", Some(ActionError::unavailable(message)), "")).unwrap();
    let running = failed("Close First first, so nothing writes to its folder.");
    assert_eq!(running.title, "First wasn't removed");
    assert_eq!(running.words, "Close First first, so nothing writes to its folder.");
    assert!(running.is_alert);
    let away = failed("cannot fetch https://example.org/a: timed out");
    assert_eq!(away.words, "The download could not be reached. Try again in a while.");
    let its_data = "First is removed. Its settings and data are where they were: the disk is full.";
    let mut shelf = super::SMALL.1.clone();
    shelf.take(Reading::Job {
        app: Some(ended("failed", Some(ActionError::io(its_data)), "")),
        updating: None,
    });
    let gone = crate::model::page::result(shelf.job.as_ref().unwrap(), &shelf).unwrap();
    assert_eq!(gone.title, "First is removed");
    assert_eq!(
        gone.words,
        "Its settings and data are where they were: the disk is full."
    );
    for raw in ["", "\n"] {
        assert_eq!(failed(raw).words, "It could not be done.");
    }
}

#[test]
fn a_no_is_acknowledged_a_cancel_is_not_and_a_job_cut_short_is_a_failure() {
    let no = ended(
        "refused",
        Some(ActionError::permission_denied("Refused at Fulcrum's ask.")),
        "",
    );
    assert_eq!(no.ended.as_ref().unwrap().how, How::CalledOff);
    let told = result(&no).unwrap();
    assert_eq!(
        (told.words.as_str(), told.is_alert),
        ("The answer was no, so nothing was changed.", false)
    );
    let called_off = view(&job(&json!({})), JobState::Cancelled, "").unwrap();
    assert_eq!(result(&called_off), None);
    let cut_short = result(&view(&job(&json!({})), JobState::Interrupted, "").unwrap()).unwrap();
    assert!(cut_short.is_alert);
    assert_eq!(view(&job(&json!({"seen": true})), JobState::Interrupted, ""), None);
}
