use std::time::Duration;

use crowbar_compositor::InputSource;

use super::ask::{
    RootHelperClient, control_reply, drawer_rect, open_drawer, press_confirm_chord, start_with_root_helper,
    wait_for_ask, wait_for_ask_ready, wait_for_no_ask,
};
use crate::common::{
    Compositor, WAIT, agent_ops::LeverOpsHarness, contract::Contract, control::Control, json::Json, own_uid,
};

const KEY_ESC: u32 = 1;
const OK: &str = r#"{"reply":"ok"}"#;

fn field(message: &str, name: &str) -> String {
    Json::read(message).field(name).text().to_string()
}

fn act(message: &str) -> Json {
    Json::read(message).field("act").clone()
}

fn shown(compositor: &Compositor) -> (String, Option<String>, Json) {
    let ask = wait_for_ask(compositor);
    (ask.id, ask.thread, Json::read(&ask.act.expect("the root helper's act")))
}

const AN_HOUR_BEFORE_THE_RECORDS_UNTIL: i64 = 1_765_310_400 - 3600;

fn nothing_more(helper: &mut RootHelperClient) {
    if let Some(sent) = helper.try_recv(Duration::from_millis(150)) {
        panic!("Fulcrum sent the root helper more: {sent}");
    }
}

fn record(contract: &mut Contract, helper: &mut RootHelperClient, case: &str) {
    helper.send(&contract.request(case));
    contract.assert_reply("yolo", &helper.recv());
    nothing_more(helper);
}

fn turned_off(contract: &mut Contract, control: &mut Control, helper: &mut RootHelperClient) {
    assert_eq!(control_reply(control, r#"{"op":"yolo_mode_off"}"#), OK);
    contract.assert_event("yolo.off", &helper.recv());
    record(contract, helper, "yolo.off");
}

fn turn_on(compositor: &Compositor, control: &mut Control, duration: &str) {
    compositor.click(drawer_rect().x + 20, 20);
    assert_eq!(
        control_reply(control, &format!(r#"{{"op":"ask_yolo_mode","duration":"{duration}"}}"#)),
        OK
    );
    assert_eq!(wait_for_ask_ready(compositor).id, "yolo-mode");
    press_confirm_chord(compositor, InputSource::Human);
    wait_for_no_ask(compositor);
}

#[test]
fn fulcrum_takes_and_answers_every_message_of_the_root_helpers_ask_channel() {
    let mut contract = Contract::of("root-helper-ask");
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut helper = RootHelperClient::connect(&socket);
    let persons = contract.request("ask.person");
    let threads = contract.request("ask.thread");
    let thread = field(&threads, "thread");
    let delegated = contract.request("ask.delegate");
    let approve_selection = |contract: &mut Contract, helper: &mut RootHelperClient| {
        let ask = wait_for_ask_ready(&compositor);
        assert_eq!(ask.id, field(&delegated, "id"));
        assert_eq!(ask.allow_rect, None);
        assert_eq!(ask.act.as_deref().map(Json::read), Some(act(&delegated)));
        press_confirm_chord(&compositor, InputSource::Human);
        contract.assert_reply("ask.yes.delegate", &helper.recv());
        wait_for_no_ask(&compositor);
    };

    helper.send(&persons);
    assert_eq!(shown(&compositor), (field(&persons, "id"), None, act(&persons)));
    let update = contract.request("update");
    helper.send(&update);
    contract.assert_reply("update", &helper.recv());
    assert_eq!(shown(&compositor), (field(&persons, "id"), None, act(&update)));
    let cancel = contract.request("cancel");
    helper.send(&cancel);
    contract.assert_reply("cancel", &helper.recv());
    wait_for_no_ask(&compositor);
    helper.send(&cancel);
    contract.assert_reply("error", &helper.recv());

    helper.send(&persons);
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    contract.assert_reply("ask.yes", &helper.recv());
    wait_for_no_ask(&compositor);

    let batch = contract.request("ask.batch");
    helper.send(&batch);
    let shown_batch = wait_for_ask(&compositor);
    assert_eq!(shown_batch.id, field(&batch, "id"));
    assert_eq!(shown_batch.act.as_deref().map(Json::read), Some(act(&batch)));
    assert_eq!(shown_batch.title, "2 acts as root");
    helper.send(&format!(r#"{{"op":"cancel","id":"{}"}}"#, field(&batch, "id")));
    contract.assert_reply("cancel", &helper.recv());
    wait_for_no_ask(&compositor);

    let update = contract.request("ask.update");
    helper.send(&update);
    let shown_update = wait_for_ask(&compositor);
    assert_eq!(shown_update.act.as_deref().map(Json::read), Some(act(&update)));
    assert_eq!(shown_update.title, "Update everything");
    helper.send(&format!(r#"{{"op":"cancel","id":"{}"}}"#, field(&update, "id")));
    contract.assert_reply("cancel", &helper.recv());
    wait_for_no_ask(&compositor);

    let longest = contract.request("ask.files");
    helper.send(&longest);
    let shown_files = wait_for_ask(&compositor);
    assert_eq!(shown_files.act.as_deref().map(Json::read), Some(act(&longest)));
    assert_eq!(shown_files.title, "Change 16 files under /etc");
    helper.send(&format!(r#"{{"op":"cancel","id":"{}"}}"#, field(&longest, "id")));
    contract.assert_reply("cancel", &helper.recv());
    wait_for_no_ask(&compositor);

    helper.send(&persons);
    wait_for_ask(&compositor);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    contract.assert_reply("ask.no.refused", &helper.recv());
    wait_for_no_ask(&compositor);

    helper.send(&threads);
    let waiting = std::time::Instant::now() + WAIT;
    while compositor.with(|state| state.ask_waiting_threads_for_tests()) != [thread.clone()] {
        assert!(std::time::Instant::now() < waiting, "the thread's ask does not wait");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(control_reply(&mut control, r#"{"op":"stop_agent"}"#), OK);
    contract.assert_reply("ask.no.stopped", &helper.recv());
    assert_eq!(control_reply(&mut control, r#"{"op":"resume_agent"}"#), OK);

    let _lever = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _shell = open_drawer(&compositor);
    assert_eq!(
        control_reply(
            &mut control,
            &format!(r#"{{"op":"ask_root_allowance","thread":"{thread}"}}"#)
        ),
        OK
    );
    wait_for_ask_ready(&compositor);
    helper.send(&delegated);
    nothing_more(&mut helper);
    press_confirm_chord(&compositor, InputSource::Human);
    approve_selection(&mut contract, &mut helper);
    helper.send(&threads);
    contract.assert_reply("ask.yes.root-allowance", &helper.recv());
    helper.send(&delegated);
    approve_selection(&mut contract, &mut helper);

    compositor.with(|state| state.set_wall_clock_for_tests(Some(AN_HOUR_BEFORE_THE_RECORDS_UNTIL)));
    record(&mut contract, &mut helper, "yolo.off");
    record(&mut contract, &mut helper, "yolo.timed");
    assert_eq!(
        compositor.with(|state| state.root_state()).until,
        Some(AN_HOUR_BEFORE_THE_RECORDS_UNTIL + 3600)
    );
    helper.send(&persons);
    contract.assert_reply("ask.yes.yolo-mode", &helper.recv());
    helper.send(&delegated);
    approve_selection(&mut contract, &mut helper);
    turned_off(&mut contract, &mut control, &mut helper);

    record(&mut contract, &mut helper, "yolo.until-off");
    let root = compositor.with(|state| state.root_state());
    assert!(root.yolo && root.until.is_none(), "{root:?}");
    turned_off(&mut contract, &mut control, &mut helper);

    turn_on(&compositor, &mut control, "1-hour");
    contract.assert_event("yolo.timed", &helper.recv());
    record(&mut contract, &mut helper, "yolo.timed");
    turned_off(&mut contract, &mut control, &mut helper);

    turn_on(&compositor, &mut control, "until-off");
    contract.assert_event("yolo.until-off", &helper.recv());
    record(&mut contract, &mut helper, "yolo.until-off");
    turned_off(&mut contract, &mut control, &mut helper);
    assert!(!compositor.with(|state| state.root_state()).yolo);

    compositor.with(crowbar_compositor::State::ask_forget_fonts_for_tests);
    helper.send(&persons);
    contract.assert_reply("ask.no.no-trusted-fonts", &helper.recv());

    contract.every_file_was_read();
}
