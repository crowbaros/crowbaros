//! The ask card's design (#720): at every kind of ask, both scales, and the
//! narrowest region, nothing overlaps, nothing is clipped, no text is under
//! 12 logical pixels, and rows stack on a narrow card. The person's own ask
//! dims every display, the card counts the asks waiting, Yes always reads
//! "Yes".

use std::{
    thread,
    time::{Duration, Instant},
};

use crowbar_compositor::{AskTestState, InputSource, ask::AskFace, geometry::Rect};
use crowbar_probe::LayerRequest;

use super::{
    ask::{
        RootHelperClient, THREAD, act_json, batch_json, click_rect, control_reply, install_act, lengthen_ask_wait,
        open_drawer, person_ask, press_confirm_chord, restore_ask_wait, send_thread_ask, start_with_root_helper,
        wait_for_ask, wait_for_ask_ready, wait_for_no_ask,
    },
    root::press_on_drawer,
};
use crate::common::{Compositor, WAIT, control::Control, own_uid};

const KEY_ESC: u32 = 1;
const OVERLAY_LAYER: u32 = 3;

fn long_command() -> String {
    act_json(
        "Run a command as root",
        None,
        &[
            (
                "Command",
                "/usr/bin/rsync -aHAX --delete --exclude /var/cache/xbps --exclude /var/log --exclude /home/crowbar/.cache / /run/media/crowbar/backup-disk/system-2026-12-10",
                true,
            ),
            ("In", "/", true),
        ],
    )
}

fn core_dump() -> String {
    act_json(
        "Copy a core dump",
        Some(
            "Programs running as you can read the copy, the Agent among them. A core holds what its program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, and one of Lever, a harness, or the keyring's daemon values from the keyring.",
        ),
        &[
            ("Core", "core.crowbar-lever.812.1765300000", true),
            ("Program", "crowbar-lever", true),
            ("Size", "3.0 MiB (3145728 bytes)", false),
            (
                "Copy to",
                "/home/crowbar/.cache/crowbaros/cores/core.crowbar-lever.812.1765300000",
                true,
            ),
        ],
    )
}

fn restart() -> String {
    act_json(
        "Restart the machine",
        Some("The machine restarts now, and apps close without saving."),
        &[("Command", "/usr/bin/reboot", true)],
    )
}

fn five_acts() -> String {
    batch_json(&[
        act_json(
            "Create a snapshot",
            Some("A read-only snapshot of the system files. Your home is not in it."),
            &[("Label", "before-update", true)],
        ),
        act_json(
            "Update all software",
            None,
            &[
                ("Command", "/usr/bin/xbps-install -Suy xbps", true),
                ("Then", "/usr/bin/xbps-install -Suy", true),
            ],
        ),
        install_act("ripgrep fd bat"),
        act_json(
            "Restart a service",
            Some("The service stops and starts again."),
            &[
                ("Service", "sshd", true),
                ("Command", "/usr/bin/sv restart /var/service/sshd", true),
            ],
        ),
        restart(),
    ])
}

/// The person's acts the layout is held at, by name.
fn persons_acts() -> Vec<(&'static str, String)> {
    vec![
        ("remove", install_act("htop")),
        ("command", long_command()),
        ("core", core_dump()),
        ("restart", restart()),
        ("batch", five_acts()),
    ]
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

/// Holds the card's floors: no text under 12 logical pixels; the head and
/// foot inside the card and clear of the act and of each other; the act's
/// text inside the act's width and clear of itself; the buttons clear of
/// each other and of the act, their words inside them.
fn holds(shown: &AskTestState, case: &str) {
    let card = shown.card_rect;
    let act = shown.act_box_rect;
    assert!(
        inside(card, shown.region),
        "{case}: card {card:?} leaves {:?}",
        shown.region
    );
    assert!(inside(act, card), "{case}: act {act:?} leaves card {card:?}");
    for text in &shown.texts {
        assert!(text.font_size >= 12.0, "{case}: {text:?} is under 12 logical pixels");
        assert!(
            text.rect.width > 0 && text.rect.height > 0,
            "{case}: {text:?} draws nothing"
        );
        if text.scrolls {
            assert!(
                text.rect.x >= act.x && text.rect.x + text.rect.width <= act.x + act.width,
                "{case}: {text:?} is clipped by the act's sides {act:?}"
            );
        } else {
            assert!(
                inside(text.rect, card),
                "{case}: {text:?} is clipped by the card {card:?}"
            );
            assert!(!text.rect.overlaps(&act), "{case}: {text:?} runs into the act {act:?}");
        }
    }
    for (index, a) in shown.texts.iter().enumerate() {
        for b in &shown.texts[index + 1..] {
            if a.scrolls == b.scrolls {
                assert!(!a.rect.overlaps(&b.rect), "{case}: {a:?} overlaps {b:?}");
            }
        }
    }
    let buttons: Vec<Rect> = [Some(shown.no_rect), Some(shown.yes_rect), shown.allow_rect]
        .into_iter()
        .flatten()
        .collect();
    for (index, button) in buttons.iter().enumerate() {
        assert!(inside(*button, card), "{case}: button {button:?} leaves the card");
        assert!(!button.overlaps(&act), "{case}: button {button:?} runs into the act");
        for other in &buttons[index + 1..] {
            assert!(!button.overlaps(other), "{case}: {button:?} overlaps {other:?}");
        }
    }
    for text in shown
        .texts
        .iter()
        .filter(|text| matches!(text.face, AskFace::Button | AskFace::Key))
    {
        assert!(
            buttons.iter().any(|button| inside(text.rect, *button)),
            "{case}: {text:?} is not inside its button"
        );
    }
}

fn set_scale(compositor: &Compositor, scale_120: u32) {
    compositor.with(move |state| {
        let number = state.outputs()[0].number;
        state.set_output_scale(number, scale_120).unwrap();
    });
}

fn refuse(compositor: &Compositor, rh: &mut RootHelperClient) {
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
}

#[test]
fn every_kind_of_persons_ask_holds_its_floors_at_1x_and_2x() {
    for scale in [120, 240] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        set_scale(&compositor, scale);
        let mut rh = RootHelperClient::connect(&socket);
        for (name, act) in persons_acts() {
            rh.send(&person_ask(name, &act));
            let shown = wait_for_ask(&compositor);
            holds(&shown, &format!("{name} at {scale}"));
            refuse(&compositor, &mut rh);
            wait_for_no_ask(&compositor);
        }
    }
}

#[test]
fn the_asks_that_turn_asks_off_hold_their_floors_at_1x_and_2x_and_carry_the_heavier_weight() {
    for scale in [120, 240] {
        let (compositor, _socket) = start_with_root_helper(own_uid());
        set_scale(&compositor, scale);
        let mut control = Control::connect(&compositor);
        let _shell = open_drawer(&compositor);
        for duration in ["until-off", "1-hour"] {
            press_on_drawer(&compositor);
            assert_eq!(
                control_reply(
                    &mut control,
                    &format!(r#"{{"op":"ask_yolo_mode","duration":"{duration}"}}"#)
                ),
                r#"{"reply":"ok"}"#
            );
            let shown = wait_for_ask(&compositor);
            assert!(shown.heavy, "YOLO mode's ask carries the heavier weight");
            holds(&shown, &format!("YOLO mode {duration} at {scale}"));
            compositor.with(|state| {
                state.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
                state.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
            });
            wait_for_no_ask(&compositor);
        }
    }
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("light", &install_act("htop")));
    assert!(
        !wait_for_ask(&compositor).heavy,
        "a one-off act carries the lighter weight"
    );
}

/// The Agent's surface as a layer of `size` at the display's bottom right.
fn agents_surface(compositor: &Compositor, size: (u32, u32)) -> crowbar_probe::Client {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{BOTTOM, RIGHT},
        keyboard_interactivity::ON_DEMAND,
    };
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size,
                anchor: BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    shell
}

#[test]
fn a_threads_ask_at_the_narrowest_region_holds_its_floors_and_stacks_its_rows_at_1x_and_2x() {
    for scale in [120, 240] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        set_scale(&compositor, scale);
        let _shell = agents_surface(&compositor, (240, 300));
        let mut rh = RootHelperClient::connect(&socket);
        for (name, act) in persons_acts() {
            send_thread_ask(&mut rh, name, THREAD, &act);
            let shown = wait_for_ask(&compositor);
            assert_eq!((shown.region.width, shown.region.height), (240, 300));
            let case = format!("{name} at the narrowest, at {scale}");
            holds(&shown, &case);
            assert!(
                shown.allow_rect.is_none() || !shown.scrollable,
                "{case}: Let this thread act as root… takes the room the act needs"
            );
            let rows: Vec<_> = shown
                .texts
                .iter()
                .filter(|text| matches!(text.face, AskFace::Label | AskFace::Machine | AskFace::Words))
                .collect();
            for pair in rows.windows(2) {
                if pair[0].face == AskFace::Label {
                    assert!(
                        pair[1].rect.y >= pair[0].rect.y + pair[0].rect.height && pair[1].rect.x == pair[0].rect.x,
                        "{case}: the label {:?} is not stacked above its value {:?}",
                        pair[0],
                        pair[1]
                    );
                }
            }
            click_rect(&compositor, shown.no_rect, InputSource::Human);
            assert!(rh.recv().contains(r#""decision":"no""#));
            wait_for_no_ask(&compositor);
        }
    }
}

#[test]
fn a_two_row_act_fits_the_narrowest_region_without_scrolling_at_1x_and_2x() {
    for scale in [120, 240] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        set_scale(&compositor, scale);
        let _shell = agents_surface(&compositor, (240, 300));
        let mut rh = RootHelperClient::connect(&socket);
        send_thread_ask(&mut rh, "install", THREAD, &install_act("ripgrep fd"));
        let shown = wait_for_ask(&compositor);
        assert!(!shown.scrollable, "at {scale}: {:?}", shown.card_rect);
    }
}

#[test]
fn on_a_wide_card_a_rows_label_sits_beside_its_value() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("wide", &install_act("htop")));
    let shown = wait_for_ask(&compositor);
    let label = shown.texts.iter().find(|text| text.face == AskFace::Label).unwrap();
    let value = shown.texts.iter().find(|text| text.face == AskFace::Machine).unwrap();
    assert_eq!(label.rect.y, value.rect.y, "{label:?} {value:?}");
    assert!(value.rect.x >= label.rect.x + label.rect.width, "{label:?} {value:?}");
}

/// How bright a pixel is, from its three channels.
fn light(pixel: u32) -> u32 {
    ((pixel >> 16) & 0xff) + ((pixel >> 8) & 0xff) + (pixel & 0xff)
}

#[test]
fn the_persons_own_ask_dims_every_display_and_a_threads_dims_the_agents_surface_alone() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    compositor.with(|state| {
        state.add_output("TEST-2", (1280, 800), 60_000);
    });
    let mut control = Control::connect(&compositor);
    control.send(r##"{"op":"set_theme","focused":"#4080c0","unfocused":"#4080c0","background":"#c0c0c0"}"##);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    let away = |compositor: &Compositor| compositor.screen(1).pixel(640, 400).unwrap();
    let here = |compositor: &Compositor| compositor.screen(0).pixel(100, 100).unwrap();
    let (away_before, here_before) = (away(&compositor), here(&compositor));

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("dims", &install_act("htop")));
    wait_for_ask(&compositor);
    assert!(
        light(here(&compositor)) < light(here_before),
        "the ask's own display is dimmed"
    );
    assert!(
        light(away(&compositor)) < light(away_before),
        "the other display is dimmed too"
    );
    refuse(&compositor, &mut rh);
    wait_for_no_ask(&compositor);
    assert_eq!(away(&compositor), away_before);

    let _shell = agents_surface(&compositor, (400, 600));
    send_thread_ask(&mut rh, "thread-dims", THREAD, &install_act("htop"));
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.output, Some(compositor.with(|state| state.outputs()[0].number)));
    assert_eq!(
        away(&compositor),
        away_before,
        "a thread's ask leaves another display as it was"
    );
    assert_eq!(
        here(&compositor),
        here_before,
        "a thread's ask leaves its display outside the Agent's surface"
    );
}

fn wait_for_count(compositor: &Compositor, count: Option<&str>) -> AskTestState {
    let deadline = Instant::now() + WAIT;
    loop {
        let shown = wait_for_ask(compositor);
        if shown.count.as_deref() == count {
            return shown;
        }
        assert!(
            Instant::now() < deadline,
            "the count reads {:?}, not {count:?}",
            shown.count
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_card_counts_the_asks_waiting_behind_it_as_they_come_and_go() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("first", &install_act("htop")));
    let shown = wait_for_count(&compositor, None);
    assert!(shown.texts.iter().all(|text| text.face != AskFace::Count));

    rh.send(&person_ask("second", &install_act("jq")));
    let shown = wait_for_count(&compositor, Some("1 more waiting"));
    let count = shown.texts.iter().find(|text| text.face == AskFace::Count).unwrap();
    let title = shown.texts.iter().find(|text| text.face == AskFace::Title).unwrap();
    let asked = shown.texts.iter().find(|text| text.face == AskFace::AskedFor).unwrap();
    let middle = count.rect.y + count.rect.height / 2;
    assert!(
        count.rect.x >= title.rect.x + title.rect.width
            && (title.rect.y..title.rect.y + title.rect.height).contains(&middle),
        "the count sits on the title's row, at its right: {count:?} {title:?}"
    );
    assert!(asked.rect.y >= title.rect.y + title.rect.height, "{asked:?}");

    rh.send(&person_ask("third", &install_act("fd")));
    wait_for_count(&compositor, Some("2 more waiting"));
    rh.send(r#"{"op":"cancel","id":"third"}"#);
    assert_eq!(rh.recv(), r#"{"reply":"ok"}"#);
    wait_for_count(&compositor, Some("1 more waiting"));

    refuse(&compositor, &mut rh);
    assert_eq!(wait_for_count(&compositor, None).id, "second");
}

fn yes_word(shown: &AskTestState) -> Vec<String> {
    shown
        .texts
        .iter()
        .filter(|text| text.face == AskFace::Button && text.rect.overlaps(&shown.yes_rect))
        .map(|text| text.text.clone())
        .collect()
}

#[test]
fn yes_reads_yes_through_the_wait_and_a_long_act_is_answered_from_its_top() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    set_scale(&compositor, 240);
    let mut rh = RootHelperClient::connect(&socket);
    lengthen_ask_wait(&compositor);
    rh.send(&person_ask("long", &five_acts()));
    let top = wait_for_ask(&compositor);
    assert!(top.scrollable && !top.ready);
    assert_eq!(yes_word(&top), ["Yes"]);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(50)).is_none(),
        "a yes during the wait counts for nothing"
    );

    restore_ask_wait(&compositor);
    let ready = wait_for_ask_ready(&compositor);
    assert_eq!(ready.scroll_y, 0);
    assert_eq!(yes_word(&ready), ["Yes"]);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(
        reply.contains(r#""id":"long""#) && reply.contains(r#""decision":"yes""#),
        "{reply}"
    );

    rh.send(&person_ask("short", &install_act("htop")));
    let short = wait_for_ask(&compositor);
    assert!(!short.scrollable);
    assert_eq!(yes_word(&short), ["Yes"]);
}

#[test]
fn at_the_narrowest_a_titled_threads_id_takes_a_line_of_its_own_and_no_separator_is_left_at_a_line_end() {
    for scale in [120, 240] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        set_scale(&compositor, scale);
        let _shell = agents_surface(&compositor, (240, 300));
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control_reply(
                &mut control,
                &format!(r#"{{"op":"thread_title","thread":"{THREAD}","title":"Set up code search"}}"#)
            ),
            r#"{"reply":"ok"}"#
        );
        let mut rh = RootHelperClient::connect(&socket);
        send_thread_ask(&mut rh, "install", THREAD, &install_act("ripgrep fd"));
        let shown = wait_for_ask(&compositor);
        assert_eq!(
            shown.asked_for,
            format!("Asked for by the Agent, in thread \u{201c}Set up code search\u{201d} \u{b7} {THREAD}")
        );
        let lines: Vec<_> = shown
            .texts
            .iter()
            .filter(|text| text.face == AskFace::AskedFor)
            .collect();
        assert_eq!(lines.len(), 2, "at {scale}: {lines:?}");
        assert_eq!(lines[1].text, THREAD);
        assert!(lines[1].rect.y >= lines[0].rect.y + lines[0].rect.height);
        assert!(!lines[0].text.trim_end().ends_with('\u{b7}'), "{:?}", lines[0].text);
        assert!(!shown.scrollable, "at {scale}");
    }
}

#[test]
fn the_persons_ask_stays_on_its_display_and_ready_as_the_queue_behind_it_changes() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    compositor.with(|state| {
        state.add_output("TEST-2", (1280, 800), 60_000);
    });
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("first", &install_act("htop")));
    let shown = wait_for_ask(&compositor);
    let ready = wait_for_ask_ready(&compositor);
    assert_eq!(ready.output, shown.output);

    let shown_on = shown.output;
    compositor.with(move |state| {
        let away = state
            .outputs()
            .iter()
            .find(|output| Some(output.number) != shown_on)
            .map(|output| output.position)
            .unwrap();
        state.pointer_moved_at(f64::from(away.0 + 640), f64::from(away.1 + 400), 10);
    });
    rh.send(&person_ask("second", &install_act("jq")));
    let counted = wait_for_count(&compositor, Some("1 more waiting"));
    assert_eq!(counted.output, shown.output, "the card does not follow the pointer");
    assert_eq!(counted.card_rect, shown.card_rect);
    assert!(counted.ready, "the card that stays where it is stays ready");
}
