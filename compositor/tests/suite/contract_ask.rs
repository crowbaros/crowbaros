use crowbar_compositor::InputSource;

use super::ask::{
    RootHelperClient, control_reply, open_drawer, press_confirm_chord, start_with_root_helper, wait_for_ask,
    wait_for_ask_ready, wait_for_no_ask,
};
use crate::common::{
    Compositor, agent_ops::LeverOpsHarness, contract::Contract, control::Control, json::Json, own_uid,
};

const KEY_ESC: u32 = 1;
const OK: &str = r#"{"reply":"ok"}"#;

fn field(message: &str, name: &str) -> String {
    Json::read(message).field(name).text().to_string()
}

fn shown(compositor: &Compositor) -> (String, Option<String>, String) {
    let ask = wait_for_ask(compositor);
    (ask.id, ask.thread, ask.act)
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

    helper.send(&persons);
    assert_eq!(
        shown(&compositor),
        (field(&persons, "id"), None, field(&persons, "act"))
    );
    let update = contract.request("update");
    helper.send(&update);
    contract.assert_reply("update", &helper.recv());
    assert_eq!(shown(&compositor), (field(&persons, "id"), None, field(&update, "act")));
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

    helper.send(&persons);
    wait_for_ask(&compositor);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    contract.assert_reply("ask.no.refused", &helper.recv());
    wait_for_no_ask(&compositor);

    helper.send(&threads);
    let waiting = std::time::Instant::now() + std::time::Duration::from_secs(2);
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
    press_confirm_chord(&compositor, InputSource::Human);
    wait_for_no_ask(&compositor);
    helper.send(&threads);
    contract.assert_reply("ask.yes.root-allowance", &helper.recv());

    compositor.with(|state| state.set_yolo_mode(true));
    helper.send(&persons);
    contract.assert_reply("ask.yes.yolo-mode", &helper.recv());
    compositor.with(|state| state.set_yolo_mode(false));

    compositor.with(crowbar_compositor::State::ask_forget_fonts_for_tests);
    helper.send(&persons);
    contract.assert_reply("ask.no.no-trusted-fonts", &helper.recv());

    contract.every_file_was_read();
}
