// SPDX-License-Identifier: MIT
use super::test_support::{PATIENCE, scripted, scripted_with_late_replies};
use super::*;
use crowbar_actions::windows::placement::{AppRule, WindowUpdate};
use std::collections::BTreeSet;

macro_rules! contract {
    ($message:literal, $direction:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/shell-control/",
            $message,
            $direction,
            ".json"
        ))
    };
}

macro_rules! exchanges {
    ($($op:literal),* $(,)?) => {
        (
            vec![$((
                contract!($op, ".request"),
                &[contract!($op, ".reply")] as &'static [&'static str],
            )),*],
            BTreeSet::from([$(concat!($op, ".request.json"), concat!($op, ".reply.json")),*]),
        )
    };
}

const THREAD: &str = "t-0123456789ab";
const PERSONS_WINDOW: &str = "0x1";
const THREADS_WINDOW: &str = "0x4";
const DISPLAY: &str = "DP-1";

fn the_desk() -> Snapshot {
    let persons = Client {
        address: PERSONS_WINDOW.into(),
        class: "org.example.Editor".into(),
        title: "notes.md".into(),
        placement: PlacementTarget::Focused,
        workspace: Workspace { id: 1 },
        output: DISPLAY.into(),
        ..Client::default()
    };
    let threads = Client {
        address: THREADS_WINDOW.into(),
        class: "org.example.Page".into(),
        title: "Example Domain".into(),
        workspace: Workspace { id: AGENT_WORKSPACE },
        thread: Some(THREAD.into()),
        agent: true,
        ..Client::default()
    };
    Snapshot {
        workspace: 1,
        clients: vec![persons.clone(), threads],
        active: persons,
        connected: true,
        locked: false,
        visiting: None,
    }
}

fn share(kind: &str, target: &str, turn_only: bool) -> ShareAllowance {
    ShareAllowance {
        thread: THREAD.into(),
        kind: kind.into(),
        target: Some(target.into()),
        turn_only,
    }
}

fn the_shares_both_grants_gave() -> Vec<ShareAllowance> {
    vec![
        share("use_window", PERSONS_WINDOW, false),
        share("use_display", DISPLAY, true),
    ]
}

fn token(of: &str) -> String {
    format!("tok:{THREAD}:{of}")
}

fn every_file_of_the_contract() -> BTreeSet<String> {
    std::fs::read_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../compositor/tests/fixtures/shell-control/"
    ))
    .unwrap()
    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
    .filter(|file| file != "README.md")
    .collect()
}

fn names(files: BTreeSet<&str>) -> BTreeSet<String> {
    files.into_iter().map(str::to_string).collect()
}

const FRAMES: &str = r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
    "background":"#11161c","agent":"#e781d2","border":0,"radius":14,"shadow":12,"opacity":100,"icons":"outline",
    "cursor_family":"outline","cursor_size":24}"##;

fn framed() -> crowbar_theme::ActiveTheme {
    let mut theme = crowbar_theme::ActiveTheme::fallback();
    theme.colors.focus = 0x49d7e8;
    theme.colors.line = 0x3b4a58;
    theme.colors.canvas = 0x11161c;
    theme.visuals.style = crowbar_theme::style::Style::Soft;
    theme
}

#[test]
fn the_shell_sends_each_request_of_fulcrums_control_contract_and_reads_each_reply() {
    let (mut script, mut read) = exchanges![
        "snapshot",
        "prepare_screenshot",
        "focus_workspace",
        "focus_window",
        "window_icon",
        "clear_window_placement",
        "configure_window_app",
        "minimize_window",
        "follow_window",
        "move_window",
        "close_window",
        "show_agent_workspace",
        "open_workspace_preview",
        "workspace_preview_area",
        "workspace_preview",
        "workspace_preview_paused",
        "close_workspace_preview",
        "arrange_agent_workspace",
        "return_window",
        "launching",
        "set_theme",
        "frame_capabilities",
        "set_frame_style",
        "start_screensaver",
        "lock",
        "unlock",
        "focus_agent",
        "unfocus_agent",
        "clipboard_start",
        "clipboard_history",
        "clipboard_clear",
        "clipboard_history",
        "grant_share",
        "grant_shares",
        "revoke_share",
        "bind_share",
        "list_shares",
        "stop_agent",
        "resume_agent",
        "ask_yolo_mode",
        "yolo_mode_off",
        "ask_root_allowance",
        "end_root_allowance",
        "thread_title",
    ];
    script.push((contract!("unlock", ".request"), &[contract!("error", ".reply")]));
    read.insert("error.reply.json");
    let (compositor, peer) = scripted(script);
    let copied = vec!["copied text".to_string(), "earlier text".to_string()];
    let (clipboard, visual, sound, used) = (token("clip"), token("vis"), token("sound"), token("use"));

    assert_eq!(compositor.snapshot().unwrap(), the_desk());
    assert_eq!(
        format!("{:?}", compositor.prepare_screenshot().unwrap()),
        r#"Target { output: "DP-1", width: 1280, height: 800, scale_120: 120, pointer: Some((97.0, 83.0)), windows: [[48, 48, 400, 300]], window_ids: ["0x1"] }"#
    );
    compositor.focus_workspace(2).unwrap();
    compositor.focus_window(PERSONS_WINDOW).unwrap();
    compositor.window_icon(PERSONS_WINDOW, &"123456ff".repeat(256)).unwrap();
    compositor
        .clear_window_placement(serde_json::to_value(WindowUpdate::ClearAll.request()).unwrap())
        .unwrap();
    let opt_out = WindowUpdate::App("foot".into(), Some(AppRule::AppDefault {}));
    compositor
        .configure_window_app(serde_json::to_value(opt_out.request()).unwrap())
        .unwrap();
    compositor.minimize_window(PERSONS_WINDOW).unwrap();
    compositor.follow_window(Some(PERSONS_WINDOW)).unwrap();
    compositor.move_window(PERSONS_WINDOW, 3).unwrap();
    compositor.close_window(PERSONS_WINDOW).unwrap();
    compositor.show_agent_workspace(THREAD).unwrap();
    compositor.open_workspace_preview(1, THREAD, THREADS_WINDOW).unwrap();
    compositor.workspace_preview_area(1, [64, 56, 160, 100]).unwrap();
    let pixels = compositor.workspace_preview(1, 8, &|| true).unwrap();
    let expected = (0..40)
        .flat_map(|index| {
            if index / 8 < 2 && index % 8 < 3 {
                [0xd0, 0x60, 0x10, 0xff]
            } else {
                [0x08, 0x0d, 0x12, 0xff]
            }
        })
        .collect::<Vec<u8>>();
    assert_eq!(pixels, PreviewFrame::Pixels(expected));
    assert_eq!(
        compositor.workspace_preview(1, 8, &|| true).unwrap(),
        PreviewFrame::Paused
    );
    compositor.close_workspace_preview(1).unwrap();
    compositor
        .arrange_agent_workspace(
            crowbar_protocol::lever::WorkspaceAction::BringHere,
            Some(THREADS_WINDOW),
            &crowbar_protocol::lever::WorkspaceExpectation {
                thread: THREAD.into(),
                workspace: 3,
                visiting: Some(THREAD.into()),
            },
        )
        .unwrap();
    compositor.return_window(THREADS_WINDOW).unwrap();
    let launching: serde_json::Value = serde_json::from_str(contract!("launching", ".reply")).unwrap();
    assert_eq!(compositor.launching().unwrap().as_str(), launching["token"]);
    let theme = framed();
    compositor.set_theme(&theme.colors).unwrap();
    compositor.frame_capabilities().unwrap();
    compositor
        .set_frame_style(
            &theme.colors,
            Some(theme.colors.agent()),
            crowbar_theme::style::SurfaceStyle {
                frame_border: 1,
                corners: 10,
                shadow: 8,
                ..theme.visuals.resolve()
            },
            Some(theme.icons.treatment),
            Some(theme.cursor),
        )
        .unwrap();
    compositor.start_screensaver().unwrap();
    compositor.lock(true).unwrap();
    compositor.lock(false).unwrap();
    compositor.agent_keyboard(true).unwrap();
    compositor.agent_keyboard(false).unwrap();
    compositor.clipboard_start().unwrap();
    assert_eq!(compositor.clipboard_history(false).unwrap(), copied);
    assert_eq!(compositor.clipboard_history(true).unwrap(), copied);
    compositor
        .grant_share(
            THREAD,
            ShareKind::UseWindow,
            Some(PERSONS_WINDOW),
            ShareScope::Allowance,
            None,
        )
        .unwrap();
    compositor
        .grant_shares(
            THREAD,
            &SharesGrantRequest {
                clipboard_scope: Some(ShareScope::Once),
                clipboard_token: Some(&clipboard),
                visual_kind: Some(ShareKind::Display),
                visual_target: Some(DISPLAY),
                visual_scope: Some(ShareScope::Once),
                visual_token: Some(&visual),
                for_recording: true,
                desktop_sound_scope: Some(ShareScope::Once),
                desktop_sound_token: Some(&sound),
                use_kind: Some(ShareKind::UseDisplay),
                use_target: Some(DISPLAY),
                use_scope: Some(ShareScope::Once),
                use_token: Some(&used),
            },
        )
        .unwrap();
    compositor
        .revoke_share(THREAD, Some(ShareKind::UseDisplay), Some(DISPLAY), Some(&used))
        .unwrap();
    compositor.bind_share("pending:1a2b-1", "t-ba9876543210").unwrap();
    assert_eq!(
        compositor.list_shares().unwrap(),
        SharesSnapshot {
            allowances: the_shares_both_grants_gave(),
            active_uses: Vec::new(),
            active_streams: Vec::new(),
            stopped: true,
        }
    );
    compositor.stop_agent().unwrap();
    compositor.resume_agent().unwrap();
    compositor.ask_yolo_mode(YoloDuration::OneHour).unwrap();
    compositor.yolo_mode_off().unwrap();
    compositor.ask_root_allowance(THREAD).unwrap();
    compositor.end_root_allowance(THREAD).unwrap();
    compositor.thread_title(THREAD, "Set up the printer").unwrap();
    let refused = compositor.lock(false).unwrap_err().to_string();
    let why: serde_json::Value = serde_json::from_str(contract!("error", ".reply")).unwrap();
    assert!(refused.contains(why["message"].as_str().unwrap()), "{refused}");

    peer.join().unwrap();
    let unread: BTreeSet<String> = every_file_of_the_contract()
        .difference(&names(read))
        .filter(|file| !file.ends_with(".event.json"))
        .cloned()
        .collect();
    assert_eq!(unread, BTreeSet::new());
}

#[test]
fn the_shell_asks_once_per_connection_and_falls_back_to_colors_on_old_or_unknown_peers() {
    for reply in [
        &[r#"{"reply":"error","message":"unknown op"}"#] as &'static [&'static str],
        &[r#"{"reply":"ok"}"#],
        &[r#"{"reply":"ok","version":1,"blur":true,"shadows":true}"#],
        &[r#"{"reply":"frame_capabilities","version":2,"blur":true,"shadows":true}"#],
        &[r#"{"reply":"frame_capabilities","version":1,"blur":"yes","shadows":true}"#],
        &[r#"{"reply":"frame_capabilities","version":1,"shadows":true}"#],
        &[r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"icons":"yes"}"#],
        &[r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"cursor":"yes"}"#],
        &[r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"agent":"yes"}"#],
    ] {
        let (compositor, peer) = scripted(vec![
            (contract!("frame_capabilities", ".request"), reply),
            (contract!("set_theme", ".request"), &[contract!("set_theme", ".reply")]),
            (contract!("set_theme", ".request"), &[contract!("set_theme", ".reply")]),
        ]);
        compositor.set_frames(&framed()).unwrap();
        compositor.set_frames(&framed()).unwrap();
        peer.join().unwrap();
    }
}

#[test]
fn a_late_capability_reply_only_delays_materials_until_the_next_update() {
    let colors = contract!("set_theme", ".request");
    let probe = contract!("frame_capabilities", ".request");
    let apply = (
        FRAMES,
        &[contract!("set_frame_style", ".reply")] as &'static [&'static str],
    );
    let (compositor, held, peer) = scripted_with_late_replies(vec![
        (probe, &[]),
        (
            colors,
            &[
                contract!("frame_capabilities", ".reply"),
                contract!("set_theme", ".reply"),
            ],
        ),
        (probe, &[contract!("frame_capabilities", ".reply")]),
        apply,
        apply,
    ]);
    if let Err(error) = compositor.set_frames(&framed()) {
        assert_eq!(error.to_string(), "The compositor's reply is late");
    }
    held.set_read_timeout(Some(PATIENCE)).unwrap();
    for _ in 0..2 {
        compositor.set_frames(&framed()).unwrap();
    }
    peer.join().unwrap();
}

#[test]
fn a_refused_style_retries_just_colors_and_reports_a_failed_fallback() {
    let refused = &[r#"{"reply":"error","message":"unsupported"}"#];
    let (compositor, peer) = scripted(vec![
        (
            contract!("frame_capabilities", ".request"),
            &[contract!("frame_capabilities", ".reply")],
        ),
        (FRAMES, refused),
        (contract!("set_theme", ".request"), &[contract!("set_theme", ".reply")]),
        (FRAMES, refused),
        (contract!("set_theme", ".request"), refused),
        (FRAMES, &[contract!("frame_capabilities", ".reply")]),
        (
            contract!("set_theme", ".request"),
            &[contract!("frame_capabilities", ".reply")],
        ),
    ]);
    compositor.set_frames(&framed()).unwrap();
    assert!(compositor.set_frames(&framed()).is_err());
    assert!(compositor.set_frames(&framed()).is_err());
    peer.join().unwrap();
}

#[test]
fn changing_the_style_reuses_the_connection() {
    use crowbar_theme::style::Style;
    let (compositor, peer) = scripted(vec![
        (
            contract!("frame_capabilities", ".request"),
            &[contract!("frame_capabilities", ".reply")],
        ),
        (FRAMES, &[contract!("set_frame_style", ".reply")]),
        (
            r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
              "background":"#11161c","agent":"#e781d2","border":1,"radius":8,"shadow":0,"opacity":100,"icons":"outline",
              "cursor_family":"outline","cursor_size":24}"##,
            &[contract!("set_frame_style", ".reply")],
        ),
        (FRAMES, &[contract!("set_frame_style", ".reply")]),
    ]);
    let mut theme = framed();
    for style in [Style::Soft, Style::Crowbar, Style::Soft] {
        theme.visuals.style = style;
        compositor.set_frames(&theme).unwrap();
    }
    peer.join().unwrap();
}

#[test]
fn the_shell_sends_no_shadow_to_a_peer_that_draws_none() {
    let (compositor, peer) = scripted(vec![
        (
            contract!("frame_capabilities", ".request"),
            &[r#"{"reply":"frame_capabilities","version":1,"blur":true,"shadows":false}"#],
        ),
        (
            r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
              "background":"#11161c","border":0,"radius":14,"shadow":0,"opacity":100}"##,
            &[contract!("set_frame_style", ".reply")],
        ),
    ]);
    compositor.set_frames(&framed()).unwrap();
    peer.join().unwrap();
}

#[test]
fn the_shell_sends_the_treatment_alone_to_a_peer_that_supports_icons() {
    use crowbar_theme::icons::{FolderColor, IconEdits, Treatment};

    let (compositor, peer) = scripted(vec![
        (
            contract!("frame_capabilities", ".request"),
            &[contract!("frame_capabilities", ".reply")],
        ),
        (
            r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
              "background":"#11161c","agent":"#e781d2","border":0,"radius":14,"shadow":12,"opacity":100,"icons":"duotone",
              "cursor_family":"outline","cursor_size":24}"##,
            &[contract!("set_frame_style", ".reply")],
        ),
    ]);
    let mut theme = framed();
    IconEdits {
        folder: Some(FolderColor::Gold),
        treatment: Some(Treatment::Duotone),
        apps: None,
    }
    .apply(&mut theme.icons);
    compositor.set_frames(&theme).unwrap();
    peer.join().unwrap();
}

#[test]
fn cursor_family_and_size_follow_their_own_capability() {
    use crowbar_theme::cursor::{CursorEdits, Family, Size};
    let mut theme = framed();
    CursorEdits {
        family: Some(Family::Solid),
        size: Some(Size::try_from(40).unwrap()),
    }
    .apply(&mut theme.cursor);
    for (caps, update) in [
        (
            &[r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"cursor":true}"#]
                as &'static [&'static str],
            r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
                "background":"#11161c","border":0,"radius":14,"shadow":12,"opacity":100,
                "cursor_family":"solid","cursor_size":40}"##,
        ),
        (
            &[r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"icons":true}"#]
                as &'static [&'static str],
            r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
                "background":"#11161c","border":0,"radius":14,"shadow":12,"opacity":100,"icons":"outline"}"##,
        ),
    ] {
        let (compositor, peer) = scripted(vec![
            (contract!("frame_capabilities", ".request"), caps),
            (update, &[contract!("set_frame_style", ".reply")]),
        ]);
        compositor.set_frames(&theme).unwrap();
        peer.join().unwrap();
    }
}

#[test]
fn high_contrast_frames_keep_a_visible_border_without_shadows() {
    let (compositor, peer) = scripted(vec![
        (
            contract!("frame_capabilities", ".request"),
            &[r#"{"reply":"frame_capabilities","version":1,"blur":true,"shadows":true}"#],
        ),
        (
            r##"{"op":"set_frame_style","version":1,"focused":"#fff477","unfocused":"#858585",
             "background":"#000000","border":2,"radius":8,"shadow":0,"opacity":100}"##,
            &[contract!("set_frame_style", ".reply")],
        ),
        (
            r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58",
             "background":"#11161c","border":0,"radius":14,"shadow":12,"opacity":100}"##,
            &[contract!("set_frame_style", ".reply")],
        ),
    ]);
    let mut theme = crowbar_theme::ActiveTheme::from_theme(&crowbar_theme::builtin::high_contrast_dark(), None);
    theme.visuals.style = crowbar_theme::style::Style::Soft;
    theme.visuals.corners = crowbar_theme::style::Corners::Rounded;
    compositor.set_frames(&theme).unwrap();
    compositor.set_frames(&framed()).unwrap();
    peer.join().unwrap();
}
