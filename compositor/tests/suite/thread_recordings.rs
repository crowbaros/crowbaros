//! What the recorder may record for a thread: who may ask, what the shares, a
//! microphone's ask and the lock allow, what a ticket stands for, what such a
//! recording shows, and everything that ends one.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use crowbar_compositor::{
    InputSource,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
};
use crowbar_probe::{Client, Toplevel};
use fulcrum_wire::{
    ArgReader, NewId, ObjectId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_ops_v1,
            crowbar_agent_recording_v1::{self, missing, reason},
            crowbar_agent_tree_v1,
        },
        crowbar_app_tree_v1::crowbar_app_tree_v1 as app_tree,
        crowbar_recorder_v1::{
            crowbar_recorder_grant_v1::{self, ending},
            crowbar_recorder_source_manager_v1,
        },
        ext_image_copy_capture_v1::ext_image_copy_capture_session_v1,
        wayland::{wl_display, wl_surface},
        wlr_layer_shell_unstable_v1::{
            zwlr_layer_shell_v1::layer::{BACKGROUND, OVERLAY, TOP as TOP_BAND},
            zwlr_layer_surface_v1::anchor::{LEFT, TOP},
        },
        xdg_shell::{xdg_popup, xdg_surface, xdg_toplevel},
    },
};

use super::{
    ask::{
        click_rect, control_reply, open_drawer, press_confirm_chord, wait_for_ask, wait_for_ask_ready, wait_for_no_ask,
    },
    recorder::{hide, layer, layer_popup},
    window_actions::own_cgroup,
};
use crate::common::{
    Compositor,
    capture::{
        CaptureFailure, CapturedFrame, LeverWayland, OpenCaptureSession, RawWayland, RecorderWayland, ThreadWayland,
    },
    connect,
    control::Control,
    trees::{TreeReader, nodes, refusal as tree_refusal},
};

const DISPLAY: &str = "TEST-1";
const THREAD: &str = "t-0123456789ab";
const OTHER: &str = "t-ba9876543210";
const MINE: u32 = 0xff20_8040;
const AGENTS: u32 = 0xff80_4020;
const CARD: u32 = 0xfff0_e010;
const POPUP: u32 = 0xff10_f0e0;
const DISPLAY_ID: u32 = 1;
const SOON: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Asking,
    Ticket(String),
    Refused(u32, u32),
}

const DESK: [&str; 3] = ["58", "alsa_input.desk", "Desk Microphone"];

#[derive(Clone, Copy)]
struct Want<'a> {
    window: Option<&'a str>,
    display: Option<&'a str>,
    desktop_sound: u32,
    seconds: u32,
    microphone: [Option<&'a str>; 3],
}

impl<'a> Want<'a> {
    fn window(id: &'a str) -> Self {
        Self {
            window: Some(id),
            display: None,
            desktop_sound: 0,
            seconds: 120,
            microphone: [None; 3],
        }
    }

    fn display() -> Self {
        Self {
            window: None,
            display: Some(DISPLAY),
            ..Self::window("")
        }
    }

    fn with_sound(self) -> Self {
        Self {
            desktop_sound: 1,
            ..self
        }
    }

    fn with_microphone(self) -> Self {
        Self {
            microphone: DESK.map(Some),
            ..self
        }
    }
}

/// Lever on a thread's socket, asking for recordings.
struct Asker {
    raw: RawWayland,
    ops: u32,
    answers: BTreeMap<u32, Vec<Answer>>,
}

fn sync(raw: &mut RawWayland, mut hear: impl FnMut(&mut RawWayland, &fulcrum_wire::Incoming)) {
    let callback = raw.alloc_id();
    raw.send(
        DISPLAY_ID,
        wl_display::Request::Sync {
            callback: NewId(callback),
        },
    )
    .unwrap();
    loop {
        let message = raw.next_event(SOON).unwrap().expect("Fulcrum answers");
        if message.header.object == callback {
            return;
        }
        hear(raw, &message);
    }
}

impl Asker {
    fn connect(path: &std::path::Path) -> Self {
        let mut raw = RawWayland::connect(path).unwrap();
        sync(&mut raw, |_, _| {});
        let ops = raw
            .bind_global(crowbar_agent_ops_v1::NAME, crowbar_agent_ops_v1::VERSION)
            .unwrap();
        Self {
            raw,
            ops,
            answers: BTreeMap::new(),
        }
    }

    fn ask(&mut self, want: Want<'_>) -> u32 {
        let id = self.raw.alloc_id();
        let [microphone, microphone_name, microphone_description] =
            want.microphone.map(|word| word.map(str::to_string));
        self.raw
            .send(
                self.ops,
                crowbar_agent_ops_v1::Request::Record {
                    id: NewId(id),
                    window_id: want.window.map(str::to_string),
                    display: want.display.map(str::to_string),
                    desktop_sound: want.desktop_sound,
                    seconds: want.seconds,
                    microphone,
                    microphone_name,
                    microphone_description,
                },
            )
            .unwrap();
        self.answers.insert(id, Vec::new());
        id
    }

    /// Everything Fulcrum has said of `id` by now.
    fn heard(&mut self, id: u32) -> Vec<Answer> {
        let answers = &mut self.answers;
        sync(&mut self.raw, |raw, message| {
            let Some(heard) = answers.get_mut(&message.header.object) else {
                return;
            };
            let mut args = ArgReader::new(&message.body, raw.fds());
            heard.push(
                match crowbar_agent_recording_v1::Event::decode(message.header.opcode, &mut args).unwrap() {
                    crowbar_agent_recording_v1::Event::Asking => Answer::Asking,
                    crowbar_agent_recording_v1::Event::Ticket { ticket } => Answer::Ticket(ticket),
                    crowbar_agent_recording_v1::Event::Refused { reason, missing } => Answer::Refused(reason, missing),
                },
            );
        });
        self.answers[&id].clone()
    }

    fn now(&mut self, want: Want<'_>) -> (u32, Vec<Answer>) {
        let id = self.ask(want);
        let heard = self.heard(id);
        (id, heard)
    }

    /// Asks, and gives the ticket that comes at once.
    fn ticket(&mut self, want: Want<'_>) -> (u32, String) {
        let (id, heard) = self.now(want);
        match heard.as_slice() {
            [Answer::Ticket(ticket)] => (id, ticket.clone()),
            other => panic!("no ticket: {other:?}"),
        }
    }

    fn let_go(&mut self, id: u32) {
        self.raw.send(id, crowbar_agent_recording_v1::Request::Destroy).unwrap();
        self.answers.remove(&id);
        sync(&mut self.raw, |_, _| {});
    }

    fn wait_for(&mut self, id: u32, count: usize) -> Vec<Answer> {
        let until = Instant::now() + SOON;
        loop {
            let heard = self.heard(id);
            if heard.len() >= count {
                return heard;
            }
            assert!(Instant::now() < until, "only {heard:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// What the recorder is told under a ticket or a key.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Granted {
    key: String,
    thread: String,
    window: Option<String>,
    display: Option<String>,
    desktop_sound: u32,
    seconds: u32,
    microphone: [Option<String>; 3],
}

struct Grant {
    object: u32,
    granted: Option<Granted>,
}

fn redeem(recorder: &mut RecorderWayland, ticket: &str) -> Grant {
    let raw = &mut recorder.wayland.raw;
    let object = raw.alloc_id();
    raw.send(
        recorder.manager_id,
        crowbar_recorder_source_manager_v1::Request::Redeem {
            id: NewId(object),
            ticket: ticket.into(),
        },
    )
    .unwrap();
    let mut granted = None;
    let mut answered = false;
    sync(raw, |raw, message| {
        if message.header.object != object {
            return;
        }
        let mut args = ArgReader::new(&message.body, raw.fds());
        match crowbar_recorder_grant_v1::Event::decode(message.header.opcode, &mut args).unwrap() {
            crowbar_recorder_grant_v1::Event::Granted {
                key,
                thread,
                window_id,
                display,
                desktop_sound,
                seconds,
                microphone,
                microphone_name,
                microphone_description,
            } => {
                granted = Some(Granted {
                    key,
                    thread,
                    window: window_id,
                    display,
                    desktop_sound,
                    seconds,
                    microphone: [microphone, microphone_name, microphone_description],
                });
            }
            crowbar_recorder_grant_v1::Event::Refused => {}
            crowbar_recorder_grant_v1::Event::Ended { .. } => panic!("it ended as it was redeemed"),
        }
        answered = true;
    });
    assert!(answered, "the recorder was told nothing");
    Grant { object, granted }
}

fn open(recorder: &mut RecorderWayland, grant: u32) -> Result<OpenCaptureSession, CaptureFailure> {
    let source = recorder.wayland.raw.alloc_id();
    recorder
        .wayland
        .raw
        .send(
            grant,
            crowbar_recorder_grant_v1::Request::CreateSource { source: NewId(source) },
        )
        .unwrap();
    recorder.wayland.open_session_for_source(source, 0)
}

/// What the recorder hears until its session stops: whether the grant ended,
/// as what, and that the session did.
fn heard_end(recorder: &mut RecorderWayland, grant: u32, session: &OpenCaptureSession) -> (Option<u32>, bool) {
    let mut told = None;
    let mut stopped = false;
    let until = Instant::now() + SOON;
    while !stopped && Instant::now() < until {
        sync(&mut recorder.wayland.raw, |raw, message| {
            let mut args = ArgReader::new(&message.body, raw.fds());
            if message.header.object == grant {
                assert!(!stopped, "it is told why after its session stopped");
                if let crowbar_recorder_grant_v1::Event::Ended { ending } =
                    crowbar_recorder_grant_v1::Event::decode(message.header.opcode, &mut args).unwrap()
                {
                    told = Some(ending);
                }
            } else if message.header.object == session.session_id
                && let Ok(ext_image_copy_capture_session_v1::Event::Stopped) =
                    ext_image_copy_capture_session_v1::Event::decode(message.header.opcode, &mut args)
            {
                stopped = true;
            }
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    (told, stopped)
}

/// A desktop with the Agent's surface, a window of the person's and one of
/// the thread's own, and the recorder.
struct Desk {
    asker: Asker,
    other: Asker,
    recorder: RecorderWayland,
    control: Control,
    lever: LeverWayland,
    socket: PathBuf,
    others_socket: PathBuf,
    persons: String,
    own: String,
    person: Client,
    person_window: Toplevel,
    _agent: Client,
    _shell: Client,
    compositor: Compositor,
}

impl Desk {
    fn new() -> Self {
        let compositor = Compositor::start();
        let mut control = Control::connect(&compositor);
        let shell = open_drawer(&compositor);
        let mut person = compositor.app();
        let person_window = person
            .open_toplevel("Calculator", "test.calc", (300, 200), MINE)
            .unwrap();
        let mut lever = compositor.lever_wayland();
        let socket = lever.create_thread_socket(THREAD).unwrap();
        let others = lever.create_thread_socket(OTHER).unwrap();
        let mut agent = connect(&socket.path).unwrap();
        agent
            .open_toplevel("Page", "org.example.Page", (320, 240), AGENTS)
            .unwrap();
        let context = lever.desktop_context().unwrap();
        let id = |title: &str| context.window_by_title(title).unwrap().id.clone();
        let (persons, own) = (id("Calculator"), id("Page"));
        control_reply(
            &mut control,
            &format!(r#"{{"op":"thread_title","thread":"{THREAD}","title":"Demo"}}"#),
        );
        Self {
            asker: Asker::connect(&socket.path),
            other: Asker::connect(&others.path),
            recorder: recorder(&compositor),
            control,
            lever,
            socket: socket.path,
            others_socket: others.path,
            persons,
            own,
            person,
            person_window,
            _agent: agent,
            _shell: shell,
            compositor,
        }
    }

    /// The person's press on the Agent's surface gives `thread` shares.
    fn give(&mut self, thread: &str, shares: &str) {
        self.said_ok(r#"{"op":"focus_agent"}"#);
        self.compositor.with(|state| {
            state.handle_key_from(InputSource::Human, 28, true, 1);
            state.handle_key_from(InputSource::Human, 28, false, 2);
        });
        self.said_ok(&format!(r#"{{"op":"grant_shares","thread":"{thread}",{shares}}}"#));
    }

    fn give_picture(&mut self, target: &Want<'_>, scope: &str) {
        let shares = visual(target, scope);
        self.give(THREAD, &shares);
    }

    fn give_sound(&mut self, scope: &str) {
        self.give(THREAD, &format!(r#""desktop_sound_scope":"{scope}""#));
    }

    fn said_ok(&mut self, request: &str) {
        assert_eq!(
            control_reply(&mut self.control, request),
            r#"{"reply":"ok"}"#,
            "{request}"
        );
    }

    fn revoke_all(&mut self) {
        self.said_ok(&format!(r#"{{"op":"revoke_share","thread":"{THREAD}"}}"#));
    }

    fn yolo(&self, on: bool) {
        self.compositor.with(move |state| state.set_yolo_mode(on));
    }

    fn lock(&self) {
        self.compositor.with(|state| state.lock("test"));
    }

    fn unlock(&self) {
        self.compositor.with(crowbar_compositor::State::unlock);
    }

    /// Starts recording what `ticket` stands for.
    fn record(&mut self, ticket: &str) -> (Grant, OpenCaptureSession) {
        let grant = redeem(&mut self.recorder, ticket);
        assert!(grant.granted.is_some(), "the ticket is refused");
        let session = open(&mut self.recorder, grant.object).unwrap();
        (grant, session)
    }

    fn take(&mut self, session: &mut OpenCaptureSession) -> CapturedFrame {
        self.recorder.wayland.take_frame(session).unwrap()
    }

    fn ended(&mut self, grant: &Grant, session: &OpenCaptureSession) -> (Option<u32>, bool) {
        heard_end(&mut self.recorder, grant.object, session)
    }

    /// The person says yes to the ask that shows.
    fn say_yes(&self) {
        wait_for_ask_ready(&self.compositor);
        press_confirm_chord(&self.compositor, InputSource::Human);
    }
}

fn recorder(compositor: &Compositor) -> RecorderWayland {
    let mut recorder = compositor.recorder();
    recorder.manager_id = recorder
        .wayland
        .raw
        .bind_global(crowbar_recorder_source_manager_v1::NAME, 2)
        .unwrap();
    recorder
}

fn visual(target: &Want<'_>, scope: &str) -> String {
    let (kind, target) = match (target.window, target.display) {
        (Some(id), _) => ("window", id),
        (None, name) => ("display", name.unwrap()),
    };
    format!(r#""visual_kind":"{kind}","visual_target":"{target}","visual_scope":"{scope}","recording":true"#)
}

fn fullscreen(client: &mut Client, window: &Toplevel, on: bool) {
    let request = if on {
        xdg_toplevel::Request::SetFullscreen { output: None }
    } else {
        xdg_toplevel::Request::UnsetFullscreen
    };
    client.request(window.toplevel, request).unwrap();
    for _ in 0..2 {
        client.roundtrip().unwrap();
    }
    client.redraw(window, (300, 200), MINE).unwrap();
    client.roundtrip().unwrap();
}

fn holds(frame: &CapturedFrame, colour: u32) -> bool {
    let rgb = colour & 0x00ff_ffff;
    frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| u32::from_le_bytes(*pixel) & 0x00ff_ffff == rgb)
}

#[derive(Clone, Copy, Debug)]
enum Of {
    Persons,
    Display,
    Own,
}

/// Holds Fulcrum's answer, in every combination of shares, sound, microphone,
/// YOLO mode, revocation and the lock, to the rule in words: a picture and a
/// sound each need a share, YOLO mode covers both, a thread's own window needs
/// none for its picture, a microphone always asks, and a locked desktop
/// records nothing. A ticket is then held to what was asked for, and to the
/// shares for once that it uses up.
fn every_combination_for(of: Of) {
    const SCOPES: [Option<&str>; 3] = [None, Some("once"), Some("allowance")];
    let mut desk = Desk::new();
    let window = match of {
        Of::Persons => Some(desk.persons.clone()),
        Of::Own => Some(desk.own.clone()),
        Of::Display => None,
    };
    let target = window.as_deref().map_or_else(Want::display, Want::window);
    let (mut tickets, mut asks, mut refusals) = (0, 0, 0);
    for case in 0..3 * 3 * 32_usize {
        let (picture, sound) = (SCOPES[case % 3], SCOPES[case / 3 % 3]);
        let [wants_sound, wants_microphone, yolo, revoked, locked] =
            [9, 18, 36, 72, 144].map(|bit| case / bit % 2 == 1);
        let said = format!(
            "{of:?} picture={picture:?} sound={sound:?} wants_sound={wants_sound} microphone={wants_microphone} yolo={yolo} revoked={revoked} locked={locked}"
        );
        if let Some(scope) = picture {
            desk.give_picture(&target, scope);
        }
        if let Some(scope) = sound {
            desk.give_sound(scope);
        }
        if revoked {
            desk.revoke_all();
        }
        desk.yolo(yolo);
        if locked {
            desk.lock();
        }
        let mut want = target;
        if wants_sound {
            want = want.with_sound();
        }
        if wants_microphone {
            want = want.with_microphone();
        }

        let picture_allowed = matches!(of, Of::Own) || yolo || picture.is_some() && !revoked;
        let sound_allowed = !wants_sound || yolo || sound.is_some() && !revoked;
        let (id, heard) = desk.asker.now(want);
        if locked {
            assert_eq!(heard, [Answer::Refused(reason::LOCKED, 0)], "{said}");
            refusals += 1;
        } else if !(picture_allowed && sound_allowed) {
            let lacking = if picture_allowed { 0 } else { missing::PICTURE }
                | if sound_allowed { 0 } else { missing::DESKTOP_SOUND };
            assert_eq!(heard, [Answer::Refused(reason::NOT_SHARED, lacking)], "{said}");
            refusals += 1;
        } else if wants_microphone {
            assert_eq!(heard, [Answer::Asking], "{said}");
            asks += 1;
        } else {
            let [Answer::Ticket(ticket)] = heard.as_slice() else {
                panic!("{said}: {heard:?}");
            };
            let grant = redeem(&mut desk.recorder, ticket);
            let granted = grant.granted.unwrap_or_else(|| panic!("{said}: the ticket is refused"));
            assert_eq!(
                (
                    granted.thread.as_str(),
                    granted.window.as_deref(),
                    granted.display.as_deref()
                ),
                (THREAD, want.window, want.display),
                "{said}"
            );
            assert_eq!(granted.desktop_sound, u32::from(wants_sound), "{said}");
            assert_eq!(granted.microphone, [None, None, None], "{said}");
            assert_eq!(granted.seconds, 120, "{said}");
            tickets += 1;
        }
        desk.asker.let_go(id);

        if !locked && !revoked && picture_allowed && sound_allowed && !wants_microphone {
            let (id, again) = desk.asker.now(want);
            let picture_again = matches!(of, Of::Own) || yolo || picture == Some("allowance");
            let sound_again = !wants_sound || yolo || sound == Some("allowance");
            assert_eq!(
                matches!(again.as_slice(), [Answer::Ticket(_)]),
                picture_again && sound_again,
                "{said}: a share for once allows one recording: {again:?}"
            );
            desk.asker.let_go(id);
        }
        if locked {
            desk.unlock();
        }
        desk.yolo(false);
        desk.revoke_all();
    }
    assert!(
        tickets > 20 && asks > 20 && refusals > 144,
        "{tickets} {asks} {refusals}"
    );
}

#[test]
fn the_persons_window_is_recorded_as_the_shares_allow_in_every_combination() {
    every_combination_for(Of::Persons);
}

#[test]
fn a_display_is_recorded_as_the_shares_allow_in_every_combination() {
    every_combination_for(Of::Display);
}

#[test]
fn a_threads_own_window_is_recorded_as_the_shares_allow_in_every_combination() {
    every_combination_for(Of::Own);
}

#[test]
fn a_share_of_one_thing_or_to_one_thread_allows_no_other_recording() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let window = Want::window(&persons);
    desk.give(THREAD, r#""clipboard_scope":"allowance""#);
    desk.give_sound("allowance");
    let lacks = |missing| vec![Answer::Refused(reason::NOT_SHARED, missing)];
    assert_eq!(desk.asker.now(window.with_sound()).1, lacks(missing::PICTURE));
    desk.give_picture(&window, "allowance");
    assert_eq!(desk.asker.now(Want::display()).1, lacks(missing::PICTURE));
    assert_eq!(
        desk.other.now(window.with_sound()).1,
        lacks(missing::PICTURE | missing::DESKTOP_SOUND),
        "a thread borrows another's shares"
    );
    let own = desk.own.clone();
    assert_eq!(desk.other.now(Want::window(&own)).1, lacks(missing::PICTURE));

    desk.revoke_all();
    let used = format!(r#""use_kind":"use_window","use_target":"{persons}","use_scope":"once""#);
    desk.give(THREAD, &used);
    let (id, _) = desk.asker.ticket(window);
    desk.asker.let_go(id);
    assert_eq!(
        desk.asker.now(window.with_sound()).1,
        lacks(missing::DESKTOP_SOUND),
        "the use of a window shares what the desktop plays"
    );
}

#[test]
fn a_request_that_is_not_whole_or_names_nothing_there_is_refused() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let persons = desk.persons.clone();
    let window = Want::window(&persons);
    let both = Want {
        display: Some(DISPLAY),
        ..window
    };
    let neither = Want { window: None, ..window };
    let half = |microphone| Want { microphone, ..window };
    for want in [
        both,
        neither,
        Want::window("calculator"),
        Want { seconds: 0, ..window },
        Want { seconds: 601, ..window },
        Want {
            desktop_sound: 2,
            ..window
        },
        half([Some("58"), None, None]),
        half([None, Some("alsa"), Some("Desk")]),
        half([Some("the default"), Some("alsa"), Some("Desk")]),
        half([Some("58"), Some("alsa"), Some("")]),
    ] {
        assert_eq!(desk.asker.now(want).1, [Answer::Refused(reason::INVALID_REQUEST, 0)]);
    }
    for gone in [
        Want::window("0xffffff"),
        Want {
            display: Some("NONE-1"),
            ..Want::display()
        },
    ] {
        assert_eq!(desk.asker.now(gone).1, [Answer::Refused(reason::NOT_FOUND, 0)]);
    }
    assert!(
        desk.asker.raw.next_event(Duration::ZERO).is_ok(),
        "the socket is closed"
    );
}

#[test]
fn the_agents_own_surface_is_never_recorded_for_a_thread() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let mut shell = desk.compositor.shell();
    shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 200), 0xff50_3080)
        .unwrap();
    let mut whole = desk.compositor.app();
    whole.roundtrip().unwrap();
    let agent = {
        let mut persons = recorder_list(&mut desk.recorder);
        persons
            .remove("Agent")
            .expect("the recorder is told of the popped-out surface")
    };
    assert_eq!(
        desk.asker.now(Want::window(&agent)).1,
        [Answer::Refused(reason::NOT_FOUND, 0)]
    );
}

fn recorder_list(recorder: &mut RecorderWayland) -> BTreeMap<String, String> {
    recorder.wayland.roundtrip().unwrap();
    recorder
        .wayland
        .toplevels
        .values()
        .filter(|window| !window.closed)
        .filter_map(|window| Some((window.title.clone()?, window.identifier.clone()?)))
        .collect()
}

#[test]
fn only_levers_own_process_may_ask() {
    let mut desk = Desk::new();
    let Some((parent, last)) = own_cgroup() else {
        fulcrum_sys::skip::skipped("this process sits at the top of its control group tree");
        return;
    };
    desk.yolo(true);
    for (threads, may) in [
        // This process is in a thread's group, in a group beside Lever's, or outside Lever's altogether.
        (format!("{parent}/threads"), last == "lever"),
        (format!("{parent}/{last}/threads"), false),
        ("/some-other/threads".into(), false),
    ] {
        let group = threads.clone();
        desk.compositor.with(move |state| state.set_thread_cgroups(Some(group)));
        let (id, heard) = desk.asker.now(Want::display());
        assert_eq!(
            matches!(heard.as_slice(), [Answer::Ticket(_)]),
            may,
            "beside {threads}: {heard:?}"
        );
        desk.asker.let_go(id);
    }
}

#[test]
fn a_ticket_starts_one_recording_once_and_only_as_it_was_given() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let window = Want {
        seconds: 45,
        ..Want::window(&persons)
    };
    desk.give_picture(&window, "allowance");
    let (_, ticket) = desk.asker.ticket(window);
    assert_eq!(ticket.len(), 32, "a ticket holds 128 bits");
    for guess in [
        "",
        "0",
        &ticket[..31],
        &ticket.to_uppercase().replace(char::is_numeric, "0"),
        THREAD,
    ] {
        assert_eq!(redeem(&mut desk.recorder, guess).granted, None, "{guess:?}");
    }
    let grant = redeem(&mut desk.recorder, &ticket);
    let granted = grant.granted.clone().unwrap();
    assert_eq!(
        (granted.window.as_deref(), granted.seconds),
        (Some(persons.as_str()), 45)
    );
    assert_ne!(granted.key, ticket);
    assert_eq!(
        redeem(&mut desk.recorder, &ticket).granted,
        None,
        "a ticket is used twice"
    );

    let mut session = open(&mut desk.recorder, grant.object).unwrap();
    assert!(holds(&desk.take(&mut session), MINE));
    let again = redeem(&mut desk.recorder, &granted.key);
    assert_eq!(
        again.granted,
        Some(granted.clone()),
        "the recorder cannot go on with its own grant"
    );
    desk.revoke_all();
    assert!(desk.ended(&grant, &session).1);
    assert_eq!(
        redeem(&mut desk.recorder, &granted.key).granted,
        None,
        "a key outlives its recording"
    );
}

#[test]
fn a_ticket_is_good_for_ten_seconds_and_only_while_the_shares_and_the_asker_are_there() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let window = Want::window(&persons);
    desk.give_picture(&window, "allowance");

    let (id, ticket) = desk.asker.ticket(window);
    desk.revoke_all();
    assert_eq!(redeem(&mut desk.recorder, &ticket).granted, None, "revoked");
    assert_eq!(
        desk.asker.wait_for(id, 2)[1],
        Answer::Refused(reason::NOT_SHARED, missing::PICTURE)
    );
    desk.give_picture(&window, "allowance");
    assert_eq!(
        redeem(&mut desk.recorder, &ticket).granted,
        None,
        "a refused ticket comes back with the share"
    );

    let (id, ticket) = desk.asker.ticket(window);
    desk.asker.let_go(id);
    assert_eq!(redeem(&mut desk.recorder, &ticket).granted, None, "let go of");

    let (_, ticket) = desk.asker.ticket(window);
    desk.lock();
    assert_eq!(redeem(&mut desk.recorder, &ticket).granted, None, "locked");
    desk.unlock();
    assert_eq!(redeem(&mut desk.recorder, &ticket).granted, None, "unlocked again");

    let (_, ticket) = desk.asker.ticket(window);
    std::thread::sleep(Duration::from_millis(10_050));
    assert_eq!(redeem(&mut desk.recorder, &ticket).granted, None, "ten seconds later");
}

#[test]
fn one_request_or_recording_at_a_time() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let own = desk.own.clone();
    let window = Want::window(&own);
    let busy = [Answer::Refused(reason::BUSY, 0)];
    let recording = [Answer::Refused(reason::RECORDING, 0)];

    let (asking, heard) = desk.asker.now(window.with_microphone());
    assert_eq!(heard, [Answer::Asking]);
    assert_eq!(desk.asker.now(window).1, busy, "beside its own ask");
    assert_eq!(desk.asker.now(window.with_microphone()).1, busy);
    assert_eq!(
        desk.asker.heard(asking),
        [Answer::Asking],
        "a second request answered the first"
    );
    desk.asker.let_go(asking);

    let (holding, ticket) = desk.asker.ticket(window);
    assert_eq!(desk.asker.now(window).1, busy, "beside its own ticket");
    let (grant, session) = desk.record(&ticket);
    assert_eq!(desk.asker.now(window).1, busy, "beside its own recording");
    assert_eq!(desk.other.now(Want::display()).1, recording, "beside another thread's");
    desk.asker.let_go(holding);
    assert_eq!(desk.ended(&grant, &session), (Some(ending::STOPPED), true));

    let persons = desk.recorder.wayland.open_display_session(DISPLAY).unwrap();
    assert_eq!(desk.asker.now(window).1, recording, "beside the person's");
    assert_eq!(
        desk.asker.now(window.with_microphone()).1,
        recording,
        "the person is asked for nothing while they record"
    );
    desk.recorder.wayland.close_session(&persons).unwrap();
    desk.recorder.wayland.roundtrip().unwrap();
    desk.asker.ticket(window);
}

#[test]
fn a_microphones_ask_names_it_and_the_thread_and_what_else_is_recorded() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let persons = desk.persons.clone();
    desk.asker.now(Want::window(&persons).with_sound().with_microphone());
    let shown = wait_for_ask(&desk.compositor);
    assert_eq!(shown.title, "Record with your microphone");
    assert_eq!(shown.thread.as_deref(), Some(THREAD));
    assert!(
        shown.asked_for.contains("Demo") && shown.asked_for.contains(THREAD),
        "{}",
        shown.asked_for
    );
    let body: Vec<&str> = shown.body.iter().map(|(_, text)| text.as_str()).collect();
    let said = body.join("|");
    for (label, value) in [
        ("Microphone", "Desk Microphone"),
        ("Picture", "The window \u{201c}Calculator\u{201d}"),
        ("Desktop sound", "Recorded too, calls included"),
        ("Longest", "2 minutes"),
    ] {
        let at = body
            .iter()
            .position(|text| *text == label)
            .unwrap_or_else(|| panic!("no {label}: {said}"));
        assert_eq!(body[at + 1], value, "{said}");
    }
    assert!(!shown.heavy, "it is set as an ask that turns asks off");
    assert_eq!(shown.allow_rect, None, "it offers a root allowance");
}

#[test]
fn the_persons_chord_or_press_gives_one_recording_the_microphone_that_was_named() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let own = desk.own.clone();
    let want = Want::window(&own).with_microphone();
    for press in [false, true] {
        let (id, _) = desk.asker.now(want);
        let shown = wait_for_ask_ready(&desk.compositor);
        assert_eq!(
            desk.asker.heard(id),
            [Answer::Asking],
            "it is allowed before the person answers"
        );
        if press {
            click_rect(&desk.compositor, shown.yes_rect, InputSource::Human);
        } else {
            press_confirm_chord(&desk.compositor, InputSource::Human);
            assert_eq!(
                desk.asker.heard(id),
                [Answer::Asking],
                "a chord typed into another window says yes"
            );
            desk.said_ok(r#"{"op":"focus_agent"}"#);
            press_confirm_chord(&desk.compositor, InputSource::Human);
        }
        let heard = desk.asker.wait_for(id, 2);
        let Answer::Ticket(ticket) = &heard[1] else {
            panic!("{heard:?}");
        };
        let (grant, session) = desk.record(ticket);
        assert_eq!(
            grant.granted.as_ref().unwrap().microphone,
            DESK.map(|word| Some(word.to_string()))
        );
        desk.asker.let_go(id);
        assert!(desk.ended(&grant, &session).1);
        assert_eq!(redeem(&mut desk.recorder, ticket).granted, None);

        let (next, heard) = desk.asker.now(want);
        assert_eq!(heard, [Answer::Asking], "a yes answers for the next recording too");
        desk.asker.let_go(next);
        wait_for_no_ask(&desk.compositor);
    }
}

#[test]
fn nothing_but_the_persons_hand_answers_for_a_microphone() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons).with_sound().with_microphone();
    desk.give_picture(&want, "allowance");
    desk.give_sound("allowance");
    let (id, _) = desk.asker.now(want);
    let shown = wait_for_ask_ready(&desk.compositor);

    let still_asks = |desk: &mut Desk, after: &str| {
        assert_eq!(desk.asker.heard(id), [Answer::Asking], "after {after}");
        let open = desk.compositor.with(|state| state.ask_waiting_threads_for_tests());
        assert_eq!(open, [THREAD], "after {after}");
    };
    desk.yolo(true);
    still_asks(&mut desk, "YOLO mode came on");
    for source in [InputSource::Agent, InputSource::Virtual] {
        press_confirm_chord(&desk.compositor, source);
        click_rect(&desk.compositor, shown.yes_rect, source);
        still_asks(&mut desk, "a chord and a press that are not the person's");
    }
    let (second, heard) = desk.asker.now(want);
    assert_eq!(heard, [Answer::Refused(reason::BUSY, 0)]);
    desk.asker.let_go(second);
    still_asks(&mut desk, "a second request");
    for request in [
        format!(
            r#"{{"op":"grant_shares","thread":"{THREAD}",{}}}"#,
            visual(&want, "once")
        ),
        format!(r#"{{"op":"grant_shares","thread":"{THREAD}","desktop_sound_scope":"allowance"}}"#),
        format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#),
        r#"{"op":"ask_yolo_mode","duration":"1-hour"}"#.to_string(),
        r#"{"op":"answer_ask","answer":"yes"}"#.to_string(),
        r#"{"op":"grant_share","thread":"t-0123456789ab","kind":"microphone","scope":"allowance"}"#.to_string(),
        format!(r#"{{"op":"ask","id":"microphone-1","decision":"yes","thread":"{THREAD}"}}"#),
    ] {
        assert!(
            control_reply(&mut desk.control, &request).contains(r#""reply":"error""#),
            "{request}"
        );
        still_asks(&mut desk, &request);
    }
    desk.lever.end_turn(OTHER).unwrap();
    still_asks(&mut desk, "another thread's turn ended");

    desk.compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 1, true, 1);
        state.handle_key_from(InputSource::Human, 1, false, 2);
    });
    assert_eq!(
        desk.asker.wait_for(id, 2),
        [Answer::Asking, Answer::Refused(reason::DECLINED, 0)]
    );
    wait_for_no_ask(&desk.compositor);
}

#[test]
fn a_root_allowance_answers_for_no_microphone() {
    let mut desk = Desk::new();
    let own = desk.own.clone();
    desk.said_ok(r#"{"op":"focus_agent"}"#);
    desk.compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    desk.said_ok(&format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#));
    desk.say_yes();
    wait_for_no_ask(&desk.compositor);
    assert_eq!(desk.compositor.with(|state| state.root_state().allowances), [THREAD]);
    let (id, heard) = desk.asker.now(Want::window(&own).with_microphone());
    assert_eq!(heard, [Answer::Asking]);
    wait_for_ask(&desk.compositor);
    assert_eq!(desk.asker.heard(id), [Answer::Asking]);
}

#[test]
fn an_ask_whose_share_goes_is_taken_down_and_a_yes_in_the_same_turn_allows_nothing() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons).with_microphone();
    let lacks = [Answer::Asking, Answer::Refused(reason::NOT_SHARED, missing::PICTURE)];
    for says_yes in [false, true] {
        for yolo in [false, true] {
            if yolo {
                desk.yolo(true);
            } else {
                desk.give_picture(&want, "allowance");
            }
            let (id, _) = desk.asker.now(want);
            wait_for_ask_ready(&desk.compositor);
            let answers = move |state: &mut crowbar_compositor::State| {
                if says_yes {
                    say_yes(state);
                }
                if yolo {
                    state.set_yolo_mode(false);
                }
            };
            let control = &mut desk.control;
            in_one_turn(&desk.compositor, answers, || {
                if !yolo {
                    let revoke = format!(r#"{{"op":"revoke_share","thread":"{THREAD}"}}"#);
                    assert_eq!(control_reply(control, &revoke), r#"{"reply":"ok"}"#);
                }
            });
            assert_eq!(desk.asker.wait_for(id, 2), lacks, "yes {says_yes}, YOLO {yolo}");
            wait_for_no_ask(&desk.compositor);
            desk.asker.let_go(id);
        }
    }
}

#[test]
fn an_ask_goes_with_its_request_and_leaves_nothing_to_say_yes_to() {
    type Step = fn(&mut Desk, u32);
    let steps: [(&str, Step, Option<u32>); 4] = [
        ("let go of", |desk, id| desk.asker.let_go(id), None),
        (
            "the turn ends",
            |desk, _| desk.lever.end_turn(THREAD).unwrap(),
            Some(reason::UNAVAILABLE),
        ),
        (
            "the thread ends",
            |desk, _| desk.lever.revoke_thread_shares(THREAD).unwrap(),
            Some(reason::UNAVAILABLE),
        ),
        (
            "Stop",
            |desk, _| desk.said_ok(r#"{"op":"stop_agent"}"#),
            Some(reason::STOPPED),
        ),
    ];
    let mut desk = Desk::new();
    desk.yolo(true);
    let own = desk.own.clone();
    for (name, step, refused) in steps {
        let (id, _) = desk.asker.now(Want::window(&own).with_microphone());
        wait_for_ask_ready(&desk.compositor);
        step(&mut desk, id);
        wait_for_no_ask(&desk.compositor);
        press_confirm_chord(&desk.compositor, InputSource::Human);
        if let Some(refused) = refused {
            assert_eq!(
                desk.asker.wait_for(id, 2),
                [Answer::Asking, Answer::Refused(refused, 0)],
                "{name}"
            );
        }
    }
    assert_eq!(
        desk.asker.now(Want::window(&own)).1,
        [Answer::Refused(reason::STOPPED, 0)],
        "a stopped Agent records"
    );
}

/// Each thing that ends what allowed a recording stops the recording at once,
/// and says why where the recorder could not tell.
#[test]
fn a_recording_ends_with_whatever_allowed_it() {
    type Step = fn(&mut Desk);
    let cases: [(&str, Step, Option<u32>); 9] = [
        ("every share revoked", Desk::revoke_all, Some(ending::SHARE_ENDED)),
        (
            "the picture's share revoked",
            |desk| {
                let id = desk.persons.clone();
                desk.said_ok(&format!(
                    r#"{{"op":"revoke_share","thread":"{THREAD}","kind":"window","target":"{id}"}}"#
                ));
            },
            Some(ending::SHARE_ENDED),
        ),
        (
            "the sound's share revoked",
            |desk| {
                desk.said_ok(&format!(
                    r#"{{"op":"revoke_share","thread":"{THREAD}","kind":"desktop_sound"}}"#
                ));
            },
            Some(ending::SHARE_ENDED),
        ),
        (
            "the turn ends",
            |desk| desk.lever.end_turn(THREAD).unwrap(),
            Some(ending::TURN_ENDED),
        ),
        (
            "the thread ends",
            |desk| desk.lever.revoke_thread_shares(THREAD).unwrap(),
            Some(ending::TURN_ENDED),
        ),
        ("the desktop locks", |desk| desk.lock(), None),
        (
            "the window closes",
            |desk| {
                let window = desk.person_window;
                desk.person
                    .request(window.toplevel, xdg_toplevel::Request::Destroy)
                    .unwrap();
                desk.person.roundtrip().unwrap();
            },
            None,
        ),
        (
            "Stop",
            |desk| desk.said_ok(r#"{"op":"stop_agent"}"#),
            Some(ending::STOPPED),
        ),
        (
            "Lever goes",
            |desk| desk.lever = desk.compositor.lever_wayland(),
            Some(ending::STOPPED),
        ),
    ];
    for scope in ["once", "allowance"] {
        for (name, step, told) in cases {
            let mut desk = Desk::new();
            let persons = desk.persons.clone();
            let want = Want::window(&persons).with_sound();
            desk.give_picture(&want, scope);
            desk.give_sound(scope);
            let (_, ticket) = desk.asker.ticket(want);
            let (grant, mut session) = desk.record(&ticket);
            assert!(holds(&desk.take(&mut session), MINE), "{name}");
            step(&mut desk);
            assert_eq!(desk.ended(&grant, &session), (told, true), "{scope}: {name}");
            assert!(
                open(&mut desk.recorder, grant.object).is_err(),
                "{scope}: {name}: it goes on"
            );
        }
    }
}

#[test]
fn yolo_modes_end_stops_what_it_alone_allowed() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons).with_sound();
    desk.yolo(true);
    let (id, ticket) = desk.asker.ticket(want);
    let (grant, session) = desk.record(&ticket);
    desk.yolo(false);
    assert_eq!(desk.ended(&grant, &session), (Some(ending::SHARE_ENDED), true));
    desk.asker.let_go(id);

    desk.give_picture(&want, "allowance");
    desk.give_sound("allowance");
    desk.yolo(true);
    let (_, ticket) = desk.asker.ticket(want);
    let (_, mut session) = desk.record(&ticket);
    desk.yolo(false);
    assert!(
        holds(&desk.take(&mut session), MINE),
        "an allowance does not carry it on"
    );
}

/// Has `act`, and what `asks` asks of Fulcrum on a socket, reach it in one turn
/// of its loop. A job that is sent from a turn waits for the next one.
fn in_one_turn(
    compositor: &Compositor,
    act: impl FnOnce(&mut crowbar_compositor::State) + Send + 'static,
    asks: impl FnOnce() + Send,
) {
    let (busy, is_busy) = std::sync::mpsc::channel();
    let (go_on, may_go_on) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            compositor.with(move |state| {
                busy.send(()).unwrap();
                may_go_on.recv().unwrap();
                state.remote().send(Box::new(act));
            });
        });
        is_busy.recv().unwrap();
        scope.spawn(asks);
        std::thread::sleep(Duration::from_millis(50));
        go_on.send(()).unwrap();
    });
}

#[test]
fn a_frame_asked_for_as_the_cover_goes_hides_no_reason() {
    const NOW: i64 = 1_700_000_000;
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons);
    for name in ["YOLO mode is turned off", "its time is up"] {
        let timed = name == "its time is up";
        let gone = move |state: &mut crowbar_compositor::State| {
            if timed {
                state.set_wall_clock_for_tests(Some(NOW + 601));
            } else {
                state.set_yolo_mode(false);
            }
        };
        for _ in 0..5 {
            desk.compositor.with(|state| {
                state.set_wall_clock_for_tests(Some(NOW));
                state.set_yolo_mode_until_for_tests(NOW + 600);
            });
            let (id, ticket) = desk.asker.ticket(want);
            let (grant, mut session) = desk.record(&ticket);
            desk.take(&mut session);
            let recorder = &mut desk.recorder;
            in_one_turn(&desk.compositor, gone, || {
                recorder.ask_for_frame(&session).unwrap();
                recorder.wayland.raw.flush_blocking().unwrap();
            });
            let ended = desk.ended(&grant, &session);
            assert_eq!(ended, (Some(ending::SHARE_ENDED), true), "{name}");
            desk.asker.let_go(id);
        }
    }
}

#[test]
fn a_recording_that_runs_keeps_every_other_from_beginning_at_each_step() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons);
    desk.give(THREAD, &visual(&want, "once"));
    desk.give(OTHER, &visual(&Want::display(), "once"));
    let (mine, ticket) = desk.asker.ticket(want);
    let (theirs, other_ticket) = desk.other.ticket(Want::display());
    let (grant, session) = desk.record(&ticket);
    assert_eq!(redeem(&mut desk.recorder, &other_ticket).granted, None, "two run");
    assert_eq!(desk.other.wait_for(theirs, 2)[1], Answer::Refused(reason::RECORDING, 0));
    desk.asker.let_go(mine);
    assert!(desk.ended(&grant, &session).1);
    let (theirs, other_ticket) = desk.other.ticket(Want::display());
    desk.other.let_go(theirs);

    let own = desk.recorder.wayland.open_display_session(DISPLAY).unwrap();
    assert_eq!(redeem(&mut desk.recorder, &other_ticket).granted, None);
    desk.recorder.wayland.close_session(&own).unwrap();
    desk.recorder.wayland.roundtrip().unwrap();
    let (_, unspent) = desk.other.ticket(Want::display());
    let own = desk.recorder.wayland.open_display_session(DISPLAY).unwrap();
    assert_eq!(
        redeem(&mut desk.recorder, &unspent).granted,
        None,
        "beside the person's"
    );
    desk.recorder.wayland.close_session(&own).unwrap();
    desk.recorder.wayland.roundtrip().unwrap();
    let (_, still_there) = desk.other.ticket(Want::display());
    assert!(
        redeem(&mut desk.recorder, &still_there).granted.is_some(),
        "a refusal used up the share for once"
    );
}

#[test]
fn a_yes_given_as_another_recording_starts_gives_no_ticket() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let persons = desk.persons.clone();
    desk.said_ok(r#"{"op":"focus_agent"}"#);
    for _ in 0..3 {
        let (id, _) = desk.asker.now(Want::window(&persons).with_microphone());
        wait_for_ask_ready(&desk.compositor);
        let recorder = &mut desk.recorder;
        let source = recorder.wayland.display_source(DISPLAY).unwrap();
        let mut own = None;
        in_one_turn(&desk.compositor, say_yes, || {
            own = Some(recorder.wayland.open_session_for_source(source, 0).unwrap());
        });
        let heard = desk.asker.wait_for(id, 2);
        assert_eq!(heard, [Answer::Asking, Answer::Refused(reason::RECORDING, 0)]);
        desk.recorder.wayland.close_session(&own.unwrap()).unwrap();
        desk.recorder.wayland.roundtrip().unwrap();
        desk.asker.let_go(id);
        wait_for_no_ask(&desk.compositor);
    }
}

fn say_yes(state: &mut crowbar_compositor::State) {
    for (code, down) in [
        (29, true),
        (56, true),
        (28, true),
        (28, false),
        (56, false),
        (29, false),
    ] {
        state.handle_key_from(InputSource::Human, code, down, 1);
    }
}

#[test]
fn an_ask_that_could_only_end_in_a_refusal_goes_with_the_reason() {
    type Step = fn(&mut Desk);
    let steps: [(&str, Step, u32); 4] = [
        ("the desktop locks", |desk| desk.lock(), reason::LOCKED),
        (
            "the window closes",
            |desk| {
                let window = desk.person_window;
                desk.person
                    .request(window.toplevel, xdg_toplevel::Request::Destroy)
                    .unwrap();
                desk.person.roundtrip().unwrap();
            },
            reason::NOT_FOUND,
        ),
        (
            "the person records",
            |desk| {
                desk.recorder.wayland.open_display_session(DISPLAY).unwrap();
            },
            reason::RECORDING,
        ),
        (
            "another thread records",
            |desk| {
                let (_, ticket) = desk.other.ticket(Want::display());
                desk.record(&ticket);
            },
            reason::RECORDING,
        ),
    ];
    for (name, step, refused) in steps {
        let mut desk = Desk::new();
        desk.yolo(true);
        let persons = desk.persons.clone();
        let (id, _) = desk.asker.now(Want::window(&persons).with_microphone());
        wait_for_ask_ready(&desk.compositor);
        step(&mut desk);
        assert_eq!(
            desk.asker.wait_for(id, 2),
            [Answer::Asking, Answer::Refused(refused, 0)],
            "{name}"
        );
        let waits = desk.compositor.with(|state| state.ask_waiting_threads_for_tests());
        assert!(waits.is_empty(), "{name}: it still asks");
    }
}

#[test]
fn a_share_for_once_pays_only_for_what_it_was_given_for() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    for (want, seen) in [
        (
            Want::window(&persons),
            format!(r#""visual_kind":"window","visual_target":"{persons}""#),
        ),
        (
            Want::display(),
            format!(r#""visual_kind":"display","visual_target":"{DISPLAY}""#),
        ),
    ] {
        let mut thread = ThreadWayland::connect(&desk.socket).unwrap();
        let capture = |thread: &mut ThreadWayland| match want.window {
            Some(id) => thread.capture_window(id).is_ok(),
            None => thread.capture_display(DISPLAY).is_ok(),
        };
        let refused = [Answer::Refused(reason::NOT_SHARED, missing::PICTURE)];
        desk.give(THREAD, &format!(r#"{seen},"visual_scope":"once","visual_token":"a""#));
        assert_eq!(
            desk.asker.now(want).1,
            refused,
            "a share for a capture pays for a recording"
        );
        assert!(capture(&mut thread), "a refused recording used it up");
        desk.give(
            THREAD,
            &format!(r#"{seen},"visual_scope":"once","visual_token":"b","recording":true"#),
        );
        assert!(!capture(&mut thread), "a share for a recording pays for a capture");
        let (id, ticket) = desk.asker.ticket(want);
        let (grant, session) = desk.record(&ticket);
        desk.asker.let_go(id);
        assert!(desk.ended(&grant, &session).1);
        assert_eq!(desk.asker.now(want).1, refused);
    }
}

#[test]
fn no_title_a_program_chose_pushes_the_rest_out_of_a_microphones_ask() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let title = "Report ".repeat(500);
    let title = format!("{title}\nLongest 1 second");
    desk.person
        .request(
            desk.person_window.toplevel,
            xdg_toplevel::Request::SetTitle { title: title.clone() },
        )
        .unwrap();
    desk.person.roundtrip().unwrap();
    let persons = desk.persons.clone();
    desk.asker.now(Want::window(&persons).with_sound().with_microphone());
    let shown = wait_for_ask(&desk.compositor);
    assert!(!shown.scrollable, "the ask scrolls: {:?}", shown.card_rect);
    let body: Vec<&str> = shown.body.iter().map(|(_, text)| text.as_str()).collect();
    let at = |label: &str| body.iter().position(|text| *text == label).unwrap();
    assert!(at("Microphone") < at("Desktop sound") && at("Desktop sound") < at("Longest"));
    assert!(at("Longest") < at("Picture"), "{body:?}");
    let named: String = body[at("Picture") + 1..].concat();
    assert!(named.chars().count() < 110 && named.contains('\u{2026}'), "{named}");
}

/// The shell takes back a card's share for once when the card is settled. One
/// the recording used up is not there to take, and one not used is gone.
#[test]
fn a_share_for_once_taken_back_after_its_use_leaves_the_recording_alone() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons).with_sound();
    let take_back = |desk: &mut Desk| {
        for of in [
            format!(r#""kind":"window","target":"{persons}""#),
            r#""kind":"desktop_sound""#.to_string(),
        ] {
            desk.said_ok(&format!(
                r#"{{"op":"revoke_share","thread":"{THREAD}",{of},"token":"sh-1"}}"#
            ));
        }
    };
    let shares = format!(
        r#""visual_kind":"window","visual_target":"{persons}","visual_scope":"once","visual_token":"sh-1","recording":true,"desktop_sound_scope":"once","desktop_sound_token":"sh-1""#
    );
    desk.give(THREAD, &shares);
    let (_, ticket) = desk.asker.ticket(want);
    let (_grant, mut session) = desk.record(&ticket);
    take_back(&mut desk);
    assert!(holds(&desk.take(&mut session), MINE), "the recording ended");
    desk.lever.end_turn(THREAD).unwrap();

    desk.give(THREAD, &shares);
    take_back(&mut desk);
    let missing = missing::PICTURE | missing::DESKTOP_SOUND;
    assert_eq!(desk.asker.now(want).1, [Answer::Refused(reason::NOT_SHARED, missing)]);
}

#[test]
fn a_share_for_once_given_since_carries_no_recording_on() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons);
    desk.yolo(true);
    let (_, ticket) = desk.asker.ticket(want);
    let (grant, session) = desk.record(&ticket);
    desk.give_picture(&want, "once");
    desk.yolo(false);
    assert_eq!(desk.ended(&grant, &session), (Some(ending::SHARE_ENDED), true));
}

#[test]
fn a_recording_ends_with_the_connection_that_asked_and_frees_the_recorder() {
    let mut desk = Desk::new();
    desk.yolo(true);
    let own = desk.own.clone();
    let (_, ticket) = desk.asker.ticket(Want::window(&own));
    let (grant, session) = desk.record(&ticket);
    let path = desk.lever.create_thread_socket("t-aaaaaaaaaaaa").unwrap().path;
    desk.asker = Asker::connect(&path);
    assert_eq!(desk.ended(&grant, &session), (Some(ending::STOPPED), true));

    let (id, ticket) = desk.other.ticket(Want::display());
    let (_, _session) = desk.record(&ticket);
    let elsewhere = Compositor::start();
    drop(std::mem::replace(&mut desk.recorder, recorder(&elsewhere)));
    desk.recorder = recorder(&desk.compositor);
    let shares = control_reply(&mut desk.control, r#"{"op":"list_shares"}"#);
    assert!(
        !shares.contains("active_streams"),
        "a killed recorder still watches: {shares}"
    );
    assert_eq!(
        redeem(&mut desk.recorder, &ticket).granted,
        None,
        "its next run uses the ticket again"
    );
    desk.other.let_go(id);
    let (_, ticket) = desk.other.ticket(Want::display());
    desk.record(&ticket);
}

/// Layers of the shell that Fulcrum has no word on, and one name of an ask's.
const OTHER_LAYERS: [&str; 5] = [
    "crowbaros-bar",
    "crowbaros-dock",
    "crowbaros-any-other",
    "crowbaros-wallpaper",
    "crowbaros-ask-card",
];

/// Each thing a display can show, with its band, and whether a capture by a
/// thread that has a share of the display shows it, and a recording made for
/// that thread. Both come from the one table Fulcrum has.
fn layers() -> Vec<(&'static str, u32, bool, bool)> {
    let known: Vec<_> = crowbar_compositor::layers_for_tests().collect();
    let others = OTHER_LAYERS.into_iter().map(|name| {
        let ask = known.iter().find(|(known, ..)| *known == "crowbaros-ask").unwrap();
        let (_, from_thread, from_recording) = if name.starts_with("crowbaros-ask") {
            *ask
        } else {
            ("", false, false)
        };
        (name, from_thread, from_recording)
    });
    let all = known.iter().copied().chain(others);
    all.map(|(name, from_thread, from_recording)| {
        let band = match name {
            "crowbaros-wallpaper" => BACKGROUND,
            "crowbaros-bar" | "crowbaros-dock" | "crowbaros-recording-mark" => TOP_BAND,
            _ => OVERLAY,
        };
        let captured = band != BACKGROUND && !from_thread;
        (name, band, captured, captured && !from_recording)
    })
    .collect()
}

#[test]
fn a_thread_sees_neither_the_camera_nor_a_result_card_nor_what_is_the_agents_or_private() {
    let layers = layers();
    let shown = |name: &str| {
        let layer = layers.iter().find(|(known, ..)| *known == name).unwrap();
        (layer.2, layer.3)
    };
    for name in [
        "crowbaros-recording-camera",
        "crowbaros-capture-notice",
        "crowbaros-capture",
        AGENT_NAMESPACE,
        "crowbaros-mark",
        "crowbaros-ask",
        "crowbaros-lock",
        "crowbaros-global-quote",
        "crowbaros-quote-landing",
    ] {
        assert_eq!(shown(name), (false, false), "{name}");
    }
    assert_eq!(shown("crowbaros-notifications"), (true, false));
    assert_eq!(shown("crowbaros-bar"), (true, true));
}

#[test]
fn a_recording_of_a_display_shows_no_more_than_a_capture_under_the_same_share() {
    let mut desk = Desk::new();
    desk.give_picture(&Want::display(), "allowance");
    let mut thread = ThreadWayland::connect(&desk.socket).unwrap();
    let (_, ticket) = desk.asker.ticket(Want::display());
    let (grant, _first) = desk.record(&ticket);
    let mut shell = desk.compositor.shell();
    let window = desk.person_window;
    let mut both = |desk: &mut Desk| {
        let captured = thread.capture_display(DISPLAY).unwrap();
        let mut session = open(&mut desk.recorder, grant.object).unwrap();
        let recorded = desk.take(&mut session);
        desk.recorder.wayland.close_session(&session).unwrap();
        (captured, recorded)
    };
    for (namespace, band, captured, recorded) in layers() {
        let floats = namespace.ends_with("-mark") && band == OVERLAY;
        if floats {
            fullscreen(&mut desk.person, &window, true);
        }
        if namespace == "crowbaros-capture" {
            control_reply(&mut desk.control, r#"{"op":"prepare_screenshot"}"#);
        }
        let shown = layer(&mut shell, namespace, band, TOP | LEFT, (300, 120), CARD);
        let popup = layer_popup(&mut shell, shown, (80, 60), POPUP);
        let on_screen = desk.compositor.screen(0).pixels;
        assert!(
            on_screen.contains(&CARD) && on_screen.contains(&POPUP),
            "the display does not show {namespace}"
        );
        let (capture, recording) = both(&mut desk);
        for (what, colour) in [("", CARD), (" popup", POPUP)] {
            assert_eq!(holds(&capture, colour), captured, "a capture, {namespace}{what}");
            assert_eq!(holds(&recording, colour), recorded, "a recording, {namespace}{what}");
        }
        assert!(captured || !recorded, "{namespace} is recorded and not captured");
        shell.request(popup[0], xdg_popup::Request::Destroy).unwrap();
        shell.request(popup[1], xdg_surface::Request::Destroy).unwrap();
        shell.request(popup[2], wl_surface::Request::Destroy).unwrap();
        hide(&mut shell, shown);
        if floats {
            fullscreen(&mut desk.person, &window, false);
        }
    }
}

#[test]
fn a_recording_of_a_window_is_what_a_capture_of_it_is_whatever_covers_it() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons);
    desk.give_picture(&want, "allowance");
    let mut thread = ThreadWayland::connect(&desk.socket).unwrap();
    let (_, ticket) = desk.asker.ticket(want);
    let (grant, _first) = desk.record(&ticket);
    let mut shell = desk.compositor.shell();
    let mut cover = desk.compositor.app();
    for covered in ["by nothing", "by a layer", "by a window too"] {
        match covered {
            "by a layer" => {
                layer(&mut shell, "crowbaros-any-other", OVERLAY, TOP | LEFT, (900, 700), CARD);
            }
            "by a window too" => {
                cover.open_toplevel("Cover", "test.cover", (600, 500), POPUP).unwrap();
            }
            _ => {}
        }
        let capture = thread.capture_window(&persons).unwrap();
        let mut session = open(&mut desk.recorder, grant.object).unwrap();
        let recording = desk.take(&mut session);
        desk.recorder.wayland.close_session(&session).unwrap();
        assert!(holds(&recording, MINE), "{covered}");
        assert!(!holds(&recording, CARD) && !holds(&recording, POPUP), "{covered}");
        assert!(
            recording.pixels == capture.pixels,
            "{covered}: a recording is another picture"
        );
    }
}

/// Has the person's app say `name` of its window's one control, with the frame
/// it draws next.
fn names_its_control(desk: &mut Desk, tree: u32, name: &str) {
    let surface = ObjectId(desk.person_window.surface);
    let node = app_tree::Request::Node {
        surface,
        id: 1,
        parent: 0,
        index: 0,
        role: "window".into(),
        name: name.into(),
        value: String::new(),
        states: 0,
        actions: 0,
        x: 0,
        y: 0,
        width: 10,
        height: 10,
    };
    desk.person.queue(tree, node).unwrap();
    desk.person.request(surface.0, wl_surface::Request::Commit).unwrap();
    desk.person.roundtrip().unwrap();
}

#[test]
fn a_recording_gives_nothing_of_an_apps_controls_away_and_they_change_nothing_in_it() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons);
    let tree = desk.person.bind(app_tree::NAME, app_tree::VERSION).unwrap();
    names_its_control(&mut desk, tree, "Before");
    let mut reader = TreeReader::connect(&desk.socket).unwrap();
    let read = |reader: &mut TreeReader| {
        let read = reader.read(&persons).unwrap();
        let events = reader.take(read, Duration::ZERO).unwrap();
        let names: Vec<_> = nodes(&events).into_iter().map(|node| node.name).collect();
        (names, tree_refusal(&events).map(|refusal| refusal.0))
    };
    let nothing = (Vec::new(), Some(crowbar_agent_tree_v1::reason::NOT_SHARED));

    desk.give_picture(&want, "once");
    assert_eq!(read(&mut reader), nothing, "a share for a recording gives the controls");
    let (id, ticket) = desk.asker.ticket(want);
    let (grant, mut session) = desk.record(&ticket);
    let before = desk.take(&mut session);
    assert_eq!(read(&mut reader), nothing, "a recording that runs gives them");
    names_its_control(&mut desk, tree, "After");
    let mut session = open(&mut desk.recorder, grant.object).unwrap();
    let after = desk.take(&mut session);
    assert!(before.pixels == after.pixels, "the controls are in the picture");
    assert!(
        desk.recorder.wayland.raw.bind_global(app_tree::NAME, 1).is_err(),
        "the recorder is offered them"
    );
    desk.asker.let_go(id);

    desk.give_picture(&want, "allowance");
    let (_, ticket) = desk.asker.ticket(want);
    let (grant, mut session) = desk.record(&ticket);
    desk.take(&mut session);
    assert_eq!(
        read(&mut reader).0,
        ["After"],
        "a share that lasts gives them beside a recording"
    );
    desk.revoke_all();
    let ended = desk.ended(&grant, &session);
    assert_eq!(ended, (Some(ending::SHARE_ENDED), true));
    assert_eq!(read(&mut reader), nothing);
}

#[test]
fn a_recording_of_a_display_shows_the_windows_a_capture_does() {
    const POPPED_OUT: u32 = 0xff50_3081;
    const MINIMIZED: u32 = 0xff61_1722;
    const OTHERS: u32 = 0xff72_2833;
    let mut desk = Desk::new();
    desk.yolo(true);
    let mut shell = desk.compositor.shell();
    shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 200), POPPED_OUT)
        .unwrap();
    let hidden = desk
        .person
        .open_toplevel("Hidden", "test.hidden", (260, 180), MINIMIZED)
        .unwrap();
    desk.person
        .request(hidden.toplevel, xdg_toplevel::Request::SetMinimized)
        .unwrap();
    desk.person.roundtrip().unwrap();
    let mut other = connect(&desk.others_socket).unwrap();
    other
        .open_toplevel("Theirs", "org.example.Theirs", (240, 160), OTHERS)
        .unwrap();
    let theirs = desk
        .lever
        .desktop_context()
        .unwrap()
        .window_by_title("Theirs")
        .unwrap()
        .id
        .clone();
    desk.said_ok(&format!(r#"{{"op":"move_window","id":"{theirs}","workspace":1}}"#));
    let mut thread = ThreadWayland::connect(&desk.socket).unwrap();
    let (_, ticket) = desk.asker.ticket(Want::display());
    let (_grant, mut session) = desk.record(&ticket);
    let recording = desk.take(&mut session);
    let capture = thread.capture_display(DISPLAY).unwrap();
    let screen = desk.compositor.screen(0).pixels;
    for (what, colour, on_screen, shown) in [
        ("the person's window", MINE, true, true),
        ("another thread's window on the person's workspace", OTHERS, true, true),
        ("the Agent's surface in a window of its own", POPPED_OUT, true, false),
        ("a minimized window", MINIMIZED, false, false),
        ("a window in the Agent's workspace", AGENTS, false, false),
    ] {
        assert_eq!(screen.contains(&colour), on_screen, "the display, {what}");
        assert_eq!(holds(&capture, colour), shown, "a capture, {what}");
        assert_eq!(holds(&recording, colour), shown, "a recording, {what}");
    }
}

#[test]
fn the_outline_and_the_agents_mark_show_from_the_first_moment_to_the_last() {
    let mut desk = Desk::new();
    let persons = desk.persons.clone();
    let want = Want::window(&persons);
    desk.give_picture(&want, "once");
    desk.compositor.wait_until_still();
    let before = desk.compositor.screen(0);
    let streams = |desk: &mut Desk| control_reply(&mut desk.control, r#"{"op":"list_shares"}"#);
    let (id, ticket) = desk.asker.ticket(want);
    let (grant, session) = desk.record(&ticket);
    let told = streams(&mut desk);
    let watched = format!(r#""active_streams":[{{"thread":"{THREAD}","kind":"window","target":"{persons}"}}]"#);
    assert!(told.contains(&watched), "{told}");
    desk.compositor.wait_until_still();
    assert!(desk.compositor.screen(0).pixels != before.pixels, "no outline shows");
    std::thread::sleep(Duration::from_millis(2100));
    assert!(
        streams(&mut desk).contains(&watched),
        "it is watched no more, with no frame taken"
    );
    desk.asker.let_go(id);
    assert!(desk.ended(&grant, &session).1);
    assert!(!streams(&mut desk).contains("active_streams"));
    desk.compositor.wait_until_still();
    assert!(desk.compositor.screen(0).pixels == before.pixels, "the outline stays");
}
