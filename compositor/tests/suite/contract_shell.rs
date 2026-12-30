use std::io::Write;

use crowbar_compositor::{InputSource, backend::headless::Headless};
use crowbar_probe::{Client, Toplevel};
use fulcrum_wire::{Arg, protocol::crowbar_agent_v1::crowbar_agent_ops_v1};

use super::{
    ask::{
        RootHelperClient, open_drawer_beside_work, press_confirm_chord, wait_for_ask, wait_for_ask_ready,
        wait_for_no_ask,
    },
    data_device::{DRAG_MIME, data_device, set_selection, source},
};
use crate::common::{
    self, Compositor, OUTPUT_SIZE,
    agent_ops::LeverOpsHarness,
    capture::ThreadWayland,
    contract::Contract,
    control::{Control, launch_token},
    json::Json,
    own_uid,
};

const OK: &str = r#"{"reply":"ok"}"#;
const KEY_ESC: u32 = 1;
const KEY_Q: u32 = 16;
const KEY_ENTER: u32 = 28;
const KEY_V: u32 = 47;
const KEY_DOT: u32 = 52;
const KEY_SPACE: u32 = 57;
const KEY_PRINT: u32 = 99;
const KEY_MUTE: u32 = 113;
const KEY_VOLUMEDOWN: u32 = 114;
const KEY_VOLUMEUP: u32 = 115;
const KEY_LEFTMETA: u32 = 125;
const KEY_BRIGHTNESSDOWN: u32 = 224;
const KEY_BRIGHTNESSUP: u32 = 225;
const KEY_MICMUTE: u32 = 248;

const THREAD: &str = "t-0123456789ab";
const PERSONS_WINDOW: &str = "0x1";
const THREADS_WINDOW: &str = "0x4";
const PERSONS_COLOUR: u32 = 0xff20_4080;

struct Desk {
    compositor: Compositor,
    person: Client,
    persons_window: Toplevel,
    lever: LeverOpsHarness,
    _threads: Client,
}

fn desk() -> Desk {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("DP-1", OUTPUT_SIZE, 60_000);
        state.set_backend(Headless::default());
    });
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.listen_to_pointer().unwrap();
    let persons_window = person
        .open_toplevel("notes.md", "org.example.Editor", (400, 300), PERSONS_COLOUR)
        .unwrap();
    person.roundtrip().unwrap();
    let mut lever = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    lever.thread(THREAD);
    let mut threads = common::connect(&lever.sockets[THREAD].path).unwrap();
    threads
        .open_toplevel("Example Domain", "org.example.Page", (400, 300), 0xffd0_6010)
        .unwrap();
    threads.roundtrip().unwrap();
    Desk {
        compositor,
        person,
        persons_window,
        lever,
        _threads: threads,
    }
}

fn next_reply(control: &mut Control) -> String {
    loop {
        let message = control.frame().expect("the compositor sent no reply");
        if Json::read(&message).get("reply").is_some() {
            return message;
        }
    }
}

fn reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    next_reply(control)
}

fn answered(contract: &mut Contract, control: &mut Control, op: &str) {
    let sent = reply(control, &contract.request(op));
    contract.assert_reply(op, &sent);
}

fn event(control: &mut Control, name: &str) -> String {
    loop {
        let message = control.frame().unwrap_or_else(|| panic!("no {name} event came"));
        if Json::read(&message).get("event") == Some(&Json::String(name.into())) {
            return message;
        }
    }
}

fn snapshot(control: &mut Control) -> Json {
    Json::read(&reply(control, r#"{"op":"snapshot"}"#))
}

fn window(snapshot: &Json, id: &str) -> Json {
    snapshot
        .field("windows")
        .items()
        .iter()
        .find(|window| window.field("id").text() == id)
        .unwrap_or_else(|| panic!("no window {id} in {snapshot:?}"))
        .clone()
}

fn shares(control: &mut Control) -> Json {
    Json::read(&reply(control, r#"{"op":"list_shares"}"#))
}

fn press_on_agents_surface(compositor: &Compositor) {
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 2);
    });
}

fn windows_and_workspaces(contract: &mut Contract) {
    let mut desk = desk();
    let mut control = Control::connect(&desk.compositor);

    contract.assert_event("snapshot", &control.frame().unwrap());
    answered(contract, &mut control, "snapshot");
    desk.compositor.pointer(97, 83);
    let path = desk.compositor.dir.join("idle");
    let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    desk.compositor
        .with(move |state| state.offer_idle_art(path, std::time::Duration::from_secs(120)));
    answered(contract, &mut control, "start_screensaver");
    answered(contract, &mut control, "prepare_screenshot");
    answered(contract, &mut control, "window_icon");
    answered(contract, &mut control, "clear_window_placement");
    answered(contract, &mut control, "configure_window_app");
    assert_eq!(desk.compositor.screen(0).pixel(60, 30), Some(0xff12_3456));

    answered(contract, &mut control, "focus_workspace");
    assert_eq!(snapshot(&mut control).field("workspace"), &Json::Number(2));
    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);

    answered(contract, &mut control, "move_window");
    assert_eq!(
        window(&snapshot(&mut control), PERSONS_WINDOW).field("workspace"),
        &Json::Number(3)
    );

    reply(&mut control, r#"{"op":"focus_workspace","id":3}"#);
    answered(contract, &mut control, "follow_window");
    contract.assert_event("window_bounds", &event(&mut control, "window_bounds"));
    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);

    answered(contract, &mut control, "minimize_window");
    assert_eq!(
        window(&snapshot(&mut control), PERSONS_WINDOW).field("minimized"),
        &Json::Bool(true)
    );

    answered(contract, &mut control, "focus_window");
    let now = snapshot(&mut control);
    assert_eq!(
        (
            now.field("workspace"),
            now.field("active"),
            window(&now, PERSONS_WINDOW).field("minimized")
        ),
        (
            &Json::Number(3),
            &Json::String(PERSONS_WINDOW.into()),
            &Json::Bool(false)
        )
    );

    answered(contract, &mut control, "show_agent_workspace");
    assert_eq!(snapshot(&mut control).field("visiting"), &Json::String(THREAD.into()));

    answered(contract, &mut control, "arrange_agent_workspace");
    assert_eq!(snapshot(&mut control).field("visiting"), &Json::Null);
    assert_eq!(
        window(&snapshot(&mut control), THREADS_WINDOW).field("workspace"),
        &Json::Number(3)
    );
    answered(contract, &mut control, "return_window");
    assert_eq!(
        window(&snapshot(&mut control), THREADS_WINDOW).field("workspace"),
        &Json::Number(0)
    );

    answered(contract, &mut control, "frame_capabilities");
    answered(contract, &mut control, "set_frame_style");
    desk.compositor.wait_until_still();
    assert_eq!(desk.compositor.screen(0).pixel(0, 0), Some(0xff11_161c));
    answered(contract, &mut control, "set_theme");
    desk.compositor.wait_until_still();
    assert_eq!(desk.compositor.screen(0).pixel(0, 0), Some(0xff11_161c));

    let launching = reply(&mut control, &contract.request("launching"));
    let written = Json::read(&contract.file("launching.reply.json"));
    contract.assert_reply(
        "launching",
        &launching.replace(launch_token(&launching), written.field("token").text()),
    );

    control.send(&contract.request("lock"));
    contract.assert_event("locked", &event(&mut control, "locked"));
    contract.assert_reply("lock", &next_reply(&mut control));
    assert!(desk.compositor.with(|state| state.locked()));
    control.send(&contract.request("unlock"));
    contract.assert_event("unlocked", &event(&mut control, "unlocked"));
    contract.assert_reply("unlock", &next_reply(&mut control));
    assert!(!desk.compositor.with(|state| state.locked()));

    answered(contract, &mut control, "close_window");
    desk.person.roundtrip().unwrap();
    assert!(
        desk.person.take_event(desk.persons_window.toplevel, "close").is_some(),
        "the person's window was not asked to close"
    );
}

fn keys_and_displays(contract: &mut Contract) {
    let desk = desk();
    let mut control = Control::connect(&desk.compositor);

    for (chord, name) in [
        (&[KEY_LEFTMETA][..], "launcher"),
        (&[KEY_LEFTMETA, KEY_SPACE][..], "launcher"),
        (&[KEY_LEFTMETA, 38][..], "summon"),
        (&[KEY_PRINT][..], "screenshot"),
        (&[42, KEY_PRINT][..], "edit_last_screenshot"),
        (&[KEY_LEFTMETA, KEY_PRINT][..], "record_screen"),
        (&[KEY_LEFTMETA, 42, KEY_PRINT][..], "recording_menu"),
        (&[KEY_LEFTMETA, KEY_V][..], "clipboard"),
        (&[KEY_LEFTMETA, KEY_DOT][..], "characters"),
        (&[KEY_LEFTMETA, KEY_ENTER][..], "terminal"),
        (&[KEY_LEFTMETA, 42, KEY_ENTER][..], "browser"),
        (&[KEY_LEFTMETA, 42, 20][..], "theme_switcher"),
        (&[KEY_LEFTMETA, 42, 48][..], "background_switcher"),
        (&[KEY_LEFTMETA, 42, 30][..], "appearance_settings"),
        (&[KEY_LEFTMETA, 29, 42, 19][..], "reset_appearance"),
        (&[KEY_LEFTMETA, KEY_Q][..], "quote"),
        (&[KEY_VOLUMEUP][..], "volume_up"),
        (&[KEY_VOLUMEDOWN][..], "volume_down"),
        (&[KEY_MUTE][..], "volume_mute"),
        (&[KEY_MICMUTE][..], "mic_mute"),
        (&[KEY_BRIGHTNESSUP][..], "brightness_up"),
        (&[KEY_BRIGHTNESSDOWN][..], "brightness_down"),
        (&[KEY_LEFTMETA, KEY_ESC][..], "stop_agent"),
    ] {
        desk.compositor.chord(chord);
        contract.assert_event(name, &event(&mut control, name));
    }

    desk.compositor.with(|state| {
        state.add_output("HDMI-A-1", (1920, 1080), 60_000);
    });
    contract.assert_event("outputs", &event(&mut control, "outputs"));

    desk.compositor.pointer(900, 500);
    desk.compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 100);
        state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 101);
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 102);
    });
    contract.assert_event("display_scale", &event(&mut control, "display_scale"));
}

fn clipboard_history(contract: &mut Contract) {
    let mut desk = desk();
    let mut control = Control::connect(&desk.compositor);

    answered(contract, &mut control, "clipboard_start");
    let (manager, device) = data_device(&mut desk.person);
    for text in ["earlier text", "copied text"] {
        let copied = source(&mut desk.person, manager, &[DRAG_MIME]);
        set_selection(&mut desk.person, device, Some(copied));
        desk.person.roundtrip().unwrap();
        let send = desk
            .person
            .take_event(copied, "send")
            .expect("Fulcrum did not ask for the selection");
        let [_, Arg::Fd(pipe)] = send.args.as_slice() else {
            panic!("the selection was asked for with no pipe");
        };
        std::fs::File::from(pipe.try_clone().unwrap())
            .write_all(text.as_bytes())
            .unwrap();
        drop(send);
        contract.assert_event("clipboard_changed", &event(&mut control, "clipboard_changed"));
    }

    answered(contract, &mut control, "clipboard_history");
    answered(contract, &mut control, "clipboard_clear");
    let history = Json::read(&reply(&mut control, r#"{"op":"clipboard_history"}"#));
    assert!(history.field("items").items().is_empty(), "{history:?}");
}

fn workspace_previews(contract: &mut Contract) {
    let desk = desk();
    let mut control = Control::connect(&desk.compositor);
    let _shell = open_drawer_beside_work(&desk.compositor);
    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), OK);
    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "open_workspace_preview");
    answered(contract, &mut control, "workspace_preview_area");
    answered(contract, &mut control, "workspace_preview");
    desk.compositor.with(|state| state.ask_set_covered(true));
    contract.assert_event(
        "workspace_preview_visibility",
        &event(&mut control, "workspace_preview_visibility"),
    );
    answered(contract, &mut control, "workspace_preview_paused");
    desk.compositor.with(|state| state.ask_set_covered(false));
    super::workspace_preview::visibility(&mut control, 1, true);
    answered(contract, &mut control, "close_workspace_preview");
    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "open_workspace_preview");
    desk.compositor.with(|state| state.lock("test"));
    contract.assert_event(
        "workspace_preview_ended",
        &event(&mut control, "workspace_preview_ended"),
    );
}

fn the_agents_surface_and_shares(contract: &mut Contract) {
    let mut desk = desk();
    let mut control = Control::connect(&desk.compositor);
    let _shell = open_drawer_beside_work(&desk.compositor);
    let active = |control: &mut Control| snapshot(control).field("active").clone();

    assert_eq!(active(&mut control), Json::String(PERSONS_WINDOW.into()));
    answered(contract, &mut control, "focus_agent");
    assert_eq!(active(&mut control), Json::Null);

    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "grant_share");
    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "grant_shares");

    let clicked = desk
        .lever
        .thread(THREAD)
        .click(PERSONS_WINDOW, 50, 50, crowbar_agent_ops_v1::button::LEFT, 1, 0)
        .unwrap();
    assert!(clicked.is_done(), "the thread's click was refused: {clicked:?}");
    let mut watcher = ThreadWayland::connect(&desk.lever.sockets[THREAD].path).unwrap();
    let mut stream = watcher.open_window_session(PERSONS_WINDOW).unwrap();
    watcher.take_frame(&mut stream).unwrap();
    contract.assert_event("share_take", &event(&mut control, "share_take"));
    desk.person
        .redraw(&desk.persons_window, (400, 300), 0xff44_88bb)
        .unwrap();
    watcher.take_frame(&mut stream).unwrap();
    loop {
        let changed = event(&mut control, "shares_changed");
        if !Json::read(&changed).field("active_streams").items().is_empty() {
            contract.assert_event("shares_changed", &changed);
            break;
        }
    }
    watcher.close_session(&stream).unwrap();
    watcher.roundtrip().unwrap();

    answered(contract, &mut control, "stop_agent");
    answered(contract, &mut control, "list_shares");
    answered(contract, &mut control, "resume_agent");
    assert_eq!(shares(&mut control).get("stopped"), None);

    answered(contract, &mut control, "revoke_share");
    assert_eq!(shares(&mut control).get("turn_uses"), None);

    press_on_agents_surface(&desk.compositor);
    assert_eq!(
        reply(
            &mut control,
            r#"{"op":"grant_share","thread":"pending:1a2b-1","kind":"clipboard","scope":"allowance"}"#
        ),
        OK
    );
    answered(contract, &mut control, "bind_share");
    let bound = Json::read(r#"{"thread":"t-ba9876543210","kind":"clipboard","target":null}"#);
    assert!(
        shares(&mut control).field("allowances").items().contains(&bound),
        "the pending share was not bound to its thread"
    );

    answered(contract, &mut control, "unfocus_agent");
    assert_eq!(active(&mut control), Json::String(PERSONS_WINDOW.into()));

    desk.compositor.pointer(200, 200);
    desk.person
        .open_toplevel(
            "Lever Settings",
            crowbar_compositor::LEVER_SETTINGS_APP_ID,
            (OUTPUT_SIZE.0 - 360, 480),
            PERSONS_COLOUR,
        )
        .unwrap();
    contract.assert_event("put_agent_away", &event(&mut control, "put_agent_away"));
}

const AN_HOUR_BEFORE_THE_ROOT_EVENTS_UNTIL: i64 = 1_765_310_400 - 3600;

fn asks_and_acts_as_root(contract: &mut Contract) {
    let desk = desk();
    let socket = desk.compositor.dir.join("root-helper");
    let listen_at = socket.clone();
    desk.compositor
        .with(move |state| state.listen_for_root_helper(&listen_at, own_uid()).unwrap());
    let mut control = Control::connect(&desk.compositor);
    let _shell = open_drawer_beside_work(&desk.compositor);
    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), OK);
    let root = |desk: &Desk| desk.compositor.with(|state| state.root_state());
    let say_yes = |desk: &Desk, ask: &str| {
        assert_eq!(wait_for_ask(&desk.compositor).id, ask);
        wait_for_ask_ready(&desk.compositor);
        press_confirm_chord(&desk.compositor, InputSource::Human);
        wait_for_no_ask(&desk.compositor);
    };

    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "open_workspace_preview");
    let mut helper = RootHelperClient::connect(&socket);
    helper.send(&format!(
        r#"{{"op":"ask","id":"rh-4242-2","caller":"thread","thread":"{THREAD}","act":{{"title":"Run a command as root","rows":[{{"label":"Command","value":"/usr/bin/true","machine":true}},{{"label":"In","value":"/","machine":true}}]}}}}"#
    ));
    contract.assert_event("asks", &event(&mut control, "asks"));
    answered(contract, &mut control, "thread_title");
    assert_eq!(
        wait_for_ask(&desk.compositor).asked_for,
        format!("Asked for by the Agent, in thread \u{201c}Set up the printer\u{201d} \u{b7} {THREAD}")
    );
    answered(contract, &mut control, "workspace_preview_paused");
    helper.send(r#"{"op":"cancel","id":"rh-4242-2"}"#);
    assert_eq!(helper.recv(), OK);
    wait_for_no_ask(&desk.compositor);
    super::workspace_preview::visibility(&mut control, 1, true);
    answered(contract, &mut control, "workspace_preview");
    answered(contract, &mut control, "close_workspace_preview");

    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "ask_root_allowance");
    say_yes(&desk, "root-allowance");
    assert_eq!(root(&desk).allowances, [THREAD]);

    desk.compositor
        .with(|state| state.set_wall_clock_for_tests(Some(AN_HOUR_BEFORE_THE_ROOT_EVENTS_UNTIL)));
    press_on_agents_surface(&desk.compositor);
    answered(contract, &mut control, "ask_yolo_mode");
    say_yes(&desk, "yolo-mode");
    loop {
        let told = event(&mut control, "root");
        if Json::read(&told).field("yolo") == &Json::Bool(true) {
            contract.assert_event("root", &told);
            break;
        }
    }

    answered(contract, &mut control, "yolo_mode_off");
    assert!(!root(&desk).yolo);
    answered(contract, &mut control, "end_root_allowance");
    assert!(root(&desk).allowances.is_empty());
}

fn an_unlock_where_the_unlock_authority_listens(contract: &mut Contract) {
    let compositor = Compositor::start();
    let socket = compositor.dir.join("authority");
    compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
    let mut control = Control::connect(&compositor);
    compositor.with(|state| state.lock("test"));

    let refused = reply(&mut control, &contract.request("unlock"));

    contract.assert_reply("error", &refused);
    assert!(compositor.with(|state| state.locked()), "the shell's word unlocked");
}

#[test]
fn fulcrum_takes_and_answers_every_message_of_the_shells_control_channel() {
    let mut contract = Contract::of("shell-control");
    windows_and_workspaces(&mut contract);
    keys_and_displays(&mut contract);
    clipboard_history(&mut contract);
    workspace_previews(&mut contract);
    the_agents_surface_and_shares(&mut contract);
    asks_and_acts_as_root(&mut contract);
    an_unlock_where_the_unlock_authority_listens(&mut contract);
    contract.every_file_was_read();
}
