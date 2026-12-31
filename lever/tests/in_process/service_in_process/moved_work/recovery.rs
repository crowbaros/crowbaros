use super::*;
use crowbar_lever::harness::{LaunchEvent, SubagentLaunch};
use crowbar_protocol::lever::SubagentControls;

fn update(
    thread: &str,
    session: &str,
    title: &str,
    state: Option<&str>,
    error: Option<&str>,
    run: Option<u64>,
) -> HarnessEvent {
    HarnessEvent::SubagentUpdated {
        thread_id: thread.into(),
        harness_subagent_id: session.into(),
        title: Some(title.into()),
        state: state.map(Into::into),
        error: error.map(Into::into),
        launch: Some(SubagentLaunch {
            run,
            ..Default::default()
        }),
    }
}

fn recover(rig: &mut Rig, db: &rusqlite::Connection, failure: HeldReportFailure) {
    restore_held_report_db(db, failure);
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "More.".into(),
    });
    rig.heard();
}

fn launch_reader(rig: &mut Rig, run: u64) {
    let thread = &rig.thread;
    rig.harness
        .set_subagent_controls("reader-1", SubagentControls::stop_only(run, "No messages."));
    rig.harness.push_events([
        sent_call(thread, run - 1),
        HarnessEvent::Launch {
            thread_id: thread.clone(),
            event: LaunchEvent::Started {
                run,
                calls: vec![run - 1],
            },
        },
        update(thread, "reader-1", "Reader", Some("working"), None, Some(run)),
    ]);
    rig.heard();
}

#[test]
fn a_recovered_helpers_title_update_does_not_repeat_the_runs_stop() {
    for failure in [HeldReportFailure::Insert, HeldReportFailure::None] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let db = begin_held_report(&mut rig, failure);
        rig.harness.take_calls();
        launch_reader(&mut rig, 102);
        assert_eq!(task_cancellations(&rig.harness), ["reader-1"]);
        recover(&mut rig, &db, failure);
        for run in [102, 104] {
            if run == 104 {
                launch_reader(&mut rig, run);
                assert_eq!(task_cancellations(&rig.harness), ["reader-1"]);
            }
            rig.harness
                .push_event(update(&rig.thread, "reader-1", "Read files", None, None, Some(run)));
            rig.heard();
            assert!(task_cancellations(&rig.harness).is_empty(), "run {run}");
            let record = rig.record();
            let helper = &record["turns"][2]["subagents"][0];
            assert_eq!(helper["title"], "Read files", "{record}");
            assert!(helper["controls"].is_null(), "{record}");
        }
    }
}

#[test]
fn a_failed_helpers_error_survives_report_recovery() {
    for failure in [HeldReportFailure::None, HeldReportFailure::Insert] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let db = begin_held_report(&mut rig, failure);
        rig.harness.push_event(reader(&rig.thread, "report-helper", "working"));
        rig.heard();
        let reason = "It could not read the folder.";
        rig.harness.push_event(update(
            &rig.thread,
            "report-helper",
            "Reader",
            Some("failed"),
            Some(reason),
            None,
        ));
        rig.heard();
        rig.harness
            .push_event(update(&rig.thread, "report-helper", "Reader", None, None, None));
        rig.heard();
        recover(&mut rig, &db, failure);
        let record = rig.record();
        let helper = &record["turns"][2]["subagents"][0];
        assert_eq!(helper["state"], "failed", "{record}");
        assert_eq!(helper["error"], reason, "{record}");
    }
}

#[test]
fn recovered_helpers_keep_their_parents_in_either_session_order() {
    for names in [["a", "b", "c"], ["c", "b", "a"]] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        rig.harness.take_calls();
        for (i, session) in names.iter().enumerate() {
            rig.harness
                .register_subagent(session, i.checked_sub(1).map(|parent| names[parent]));
            rig.harness
                .push_event(update(&rig.thread, session, session, Some("working"), None, None));
            rig.heard();
            assert_eq!(task_cancellations(&rig.harness), [*session]);
        }
        recover(&mut rig, &db, HeldReportFailure::Insert);
        assert!(task_cancellations(&rig.harness).is_empty());
        let record = rig.record();
        let helpers = record["turns"][2]["subagents"].as_array().unwrap();
        assert_eq!(helpers.len(), names.len(), "{record}");
        let find = |name: &str| helpers.iter().find(|sub| sub["title"] == name).unwrap();
        for pair in names.windows(2) {
            assert_eq!(find(pair[1])["parent"], find(pair[0])["subagent"], "{record}");
        }
    }
}
