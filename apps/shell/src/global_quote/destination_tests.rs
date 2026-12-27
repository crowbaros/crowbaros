use super::{GlobalQuotePopover, Model, QuoteSource, open_quote_popover};
use crate::agent::{AgentIntent, ThreadAction, wire::parse_agent_event};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::json;

fn with_draft(cx: &mut TestAppContext) -> Entity<Model> {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = crate::tests::test_model(Default::default(), cx);
    model.update(cx, |m, _| {
        m.agent = crate::agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&json!({"event":"projects","projects":[
                {"id":"book","name":"Manuscript","primary":"/work/Manuscript"},
                {"id":"notes","name":"Notes","primary":"/work/Notes","folders":["/work/Field Maps"]}
            ]}))
            .unwrap(),
        );
        m.agent.handle_event(
            parse_agent_event(&json!({"event":"threads","threads":[
                {"thread":"a","title":"Outline","project":"book","cwd":"/work/Manuscript"},
                {"thread":"b","title":"Outline","project":"notes","cwd":"/work/Notes"}
            ]}))
            .unwrap(),
        );
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("book".into())));
        m.agent
            .handle_intent(AgentIntent::DraftChanged("Keep these notes".into()));
    });
    model
}

fn opened(cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    open_quote(with_draft(cx), cx)
}

fn open_quote(model: Entity<Model>, cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    let source = QuoteSource {
        app_id: Some("com.crowbaros.Editor".into()),
        file_path: Some("/work/Manuscript/chapter.txt".into()),
        ..Default::default()
    };
    assert!(cx.update(|cx| open_quote_popover(
        &model,
        "Virtual-1".into(),
        (450, 545),
        super::QuoteContent {
            destination: None,
            text: "Selected passage".into(),
            source,
            images: Vec::new(),
            offer: None
        },
        cx
    )));
    let handle = cx
        .windows()
        .into_iter()
        .find(|w| w.downcast::<GlobalQuotePopover>().is_some())
        .unwrap();
    let win = VisualTestContext::from_window(handle, cx);
    win.simulate_resize(size(px(720.), px(575.)));
    win.run_until_parked();
    (model, win)
}

fn click(win: &mut VisualTestContext, role: Role, name: &str) {
    let scale = win.update(|w, _| w.scale_factor());
    let at = crowbar_ui::assert_window_tree(win)
        .find(role, name)
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_click(at, Default::default());
    win.run_until_parked();
}

fn check_quote_display(cx: &mut TestAppContext, stage_first: bool) {
    let (model, mut win) = opened(cx);
    let display = crate::tests::change_primary_display(&mut win);
    win.simulate_display_geometry_change(
        display,
        gpui::Bounds::new(gpui::point(px(1920.), px(0.)), size(px(1024.), px(768.))),
        None,
    );
    win.simulate_resize(size(px(1024.), px(768.)));
    win.run_until_parked();
    if stage_first {
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let handle = model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_none());
            m.quote_landing.unwrap()
        });
        let mut landing = VisualTestContext::from_window(handle, cx);
        landing.simulate_resize(size(px(super::LANDING_WIDTH), px(super::LANDING_HEIGHT)));
        landing.run_until_parked();
        landing.update(|w, cx| assert_eq!(w.display(cx).unwrap().id(), display));
        click(&mut landing, Role::Button, "Open staged quote");
    } else {
        win.simulate_keystrokes("ctrl-enter");
        win.run_until_parked();
    }
    let surface = model.read_with(cx, |m, _| {
        assert_eq!(m.agent.total_staged_quotes(), 1);
        assert_eq!(m.agent.current_draft(), "Keep these notes");
        assert!(!m.agent.state().sending());
        m.agent_window.unwrap()
    });
    surface
        .downcast::<crate::drawer::AgentSurface>()
        .unwrap()
        .update(cx, |view, w, cx| {
            assert_eq!(w.display(cx).unwrap().id(), display);
            assert_eq!(view.display_width, 1024.);
            assert_eq!(view.left, 683.);
        })
        .unwrap();
}

#[gpui::test]
fn staging_a_desktop_quote_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (model, mut win) = opened(cx);
    win.simulate_input("Check ");
    win.update(|w, cx| {
        let root = w.root::<GlobalQuotePopover>().unwrap().unwrap();
        let input = root.read(cx).card.comment().clone();
        input.update(cx, |field, cx| {
            let delay = cx.background_executor().timer(Duration::from_secs(2));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                Some("the dates".into())
            });
            field.receive_comment_paste(read, cx);
        });
    });
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-enter");
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Button, "Stage").unwrap().disabled);
    assert!(tree.find(Role::Status, "Pasting text…").is_some());
    let waiting = crowbar_ui::capture_window_tree(&mut win).unwrap();
    for label in ["Stage", "Open draft"] {
        assert!(
            waiting
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(label) && n.description() == Some("Pasting text…")),
            "{label}"
        );
    }
    win.executor().advance_clock(Duration::from_secs(3));
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    win.simulate_keystrokes("ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        let snap = m.agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, "Check the dates");
        assert_eq!(snap.draft, "Keep these notes");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn opening_the_quote_uses_the_quotes_display_and_width(cx: &mut TestAppContext) {
    check_quote_display(cx, false);
}

#[gpui::test]
fn opening_the_staged_quote_uses_the_quotes_display_and_width(cx: &mut TestAppContext) {
    check_quote_display(cx, true);
}

#[gpui::test]
fn keyboard_search_opens_a_fresh_project_draft_for_review_and_leaves_the_source_draft_alone(cx: &mut TestAppContext) {
    let (model, mut win) = opened(cx);
    win.simulate_input("Please check this");
    win.simulate_keystrokes("ctrl-p");
    win.simulate_input("new field maps");
    win.simulate_keystrokes("down up enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        tree.find(Role::Button, "Change destination, New thread in Notes, /work/Notes")
            .is_some()
    );
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    win.simulate_keystrokes("ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.agent_window.is_some());
        assert_eq!(m.agent.state().cwd(), Some("/work/Notes"));
        assert!(!m.agent.state().sending());
        let snap = m.agent.render_snapshot();
        assert_eq!(snap.staged_quotes.len(), 1);
        assert_eq!(snap.staged_quotes[0].markdown, "Selected passage");
        assert_eq!(snap.staged_quotes[0].comment, "Please check this");
        assert!(snap.unsent_threads.iter().any(|draft| draft.text == "Keep these notes"));
    });
}

#[gpui::test]
fn a_quote_keeps_its_destination_and_uses_current_project_preferences(cx: &mut TestAppContext) {
    let (model, mut win) = opened(cx);
    win.simulate_keystrokes("ctrl-p");
    win.simulate_input("new field maps");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({"event":"projects","projects":[
                {"id":"book","name":"Manuscript","primary":"/work/Manuscript"},
                {"id":"notes","name":"Notes","primary":"/work/Notes","folders":["/work/Field Maps"],
                 "start":{"instance":"opencode","model":"acme/large"}}
            ]}))
            .unwrap(),
        );
    });
    win.simulate_keystrokes("ctrl-p");
    win.run_until_parked();
    let selected = crowbar_ui::assert_window_tree(&mut win)
        .find(Role::ListBoxOption, "New thread in Notes, /work/Notes")
        .unwrap()
        .selected;
    win.simulate_keystrokes("escape ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.agent_window.is_some());
        assert_eq!(m.agent.state().cwd(), Some("/work/Notes"));
        assert_eq!(m.agent.state().shown_model().as_deref(), Some("acme/large"));
        assert!(!m.agent.state().sending());
        let snap = m.agent.render_snapshot();
        assert_eq!(snap.staged_quotes.len(), 1);
        assert_eq!(snap.staged_quotes[0].markdown, "Selected passage");
        assert!(snap.unsent_threads.iter().any(|draft| draft.text == "Keep these notes"));
    });
    assert_eq!(selected, Some(true));
}

#[gpui::test]
fn a_click_stages_in_the_project_conversation_without_sending_or_replacing_a_draft(cx: &mut TestAppContext) {
    let (model, mut win) = opened(cx);
    win.simulate_keystrokes("ctrl-p");
    win.simulate_input("conversation");
    click(
        &mut win,
        Role::ListBoxOption,
        "Project conversation in Notes, /work/Notes",
    );
    assert!(focused(&mut win, crate::quote_card::Stop::Comment));
    win.simulate_input("Review this");
    win.simulate_keystrokes("ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.agent_window.is_some());
        assert_eq!(m.agent.state().draft_project().unwrap().id, "notes");
        assert!(m.agent.state().thread().is_none());
        assert!(!m.agent.state().sending());
        let snapshot = m.agent.render_snapshot();
        assert!(snapshot.conversation_draft);
        assert_eq!(snapshot.staged_quotes.len(), 1);
        assert_eq!(snapshot.staged_quotes[0].markdown, "Selected passage");
        assert_eq!(snapshot.staged_quotes[0].comment, "Review this");
        assert!(snapshot.unsent_threads.iter().any(|d| d.text == "Keep these notes"));
    });
}

#[gpui::test]
fn a_click_stages_only_on_the_named_existing_thread_in_the_chosen_project(cx: &mut TestAppContext) {
    let (model, mut win) = opened(cx);
    click(
        &mut win,
        Role::Button,
        "Change destination, Draft · Keep these notes, Manuscript · /work/Manuscript",
    );
    win.simulate_input("outline");
    click(&mut win, Role::ListBoxOption, "Outline, Notes · /work/Notes");
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Button, "Change destination, Outline, Notes · /work/Notes")
            .is_some()
    );
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Label, "Source, Editor\n/work/Manuscript/chapter.txt")
            .is_some()
    );
    click(&mut win, Role::Button, "Stage");
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.staged_quotes_for_key("b"), 1);
        assert_eq!(m.agent.staged_quotes_for_key("a"), 0);
        assert_eq!(m.agent.current_draft(), "Keep these notes");
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn reviewing_a_quote_focuses_the_message_box_even_when_the_thread_was_left_reading(cx: &mut TestAppContext) {
    let model = with_draft(cx);
    let place = crate::agent::ReadingPlace {
        message: None,
        offset: -200,
        turn: 1,
        distance: -8,
        height: 50,
        at_bottom: false,
        composer: false,
    };
    model.update(cx, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("b".into())));
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"b","cwd":"/work/Notes","turns":[]})).unwrap(),
        );
        m.agent.handle_intent(AgentIntent::RememberPlace {
            thread: "b".into(),
            place,
        });
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::New));
    });
    let (model, mut win) = open_quote(model, cx);
    win.simulate_keystrokes("ctrl-p end enter ctrl-enter");
    win.run_until_parked();
    let handle = model.read_with(cx, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("b"));
        assert_eq!(m.agent.staged_quotes_for_key("b"), 1);
        assert_eq!(m.agent.render_snapshot().place, Some(place));
        m.agent_window.unwrap()
    });
    let mut drawer = VisualTestContext::from_window(handle, cx);
    drawer.simulate_input("Check this");
    drawer.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.current_draft(), "Check this");
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn reviewing_a_quote_in_the_current_thread_closes_its_project_panel(cx: &mut TestAppContext) {
    let model = with_draft(cx);
    cx.update(|cx| crate::drawer::open_to_target(&model, Some("b".into()), "Virtual-1".into(), 1280., None, cx));
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"b","cwd":"/work/Notes","turns":[]})).unwrap(),
        );
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::InspectProject("notes".into())));
        assert!(m.agent.project_form_open());
    });
    let (model, mut win) = open_quote(model, cx);
    win.simulate_keystrokes("ctrl-enter");
    win.run_until_parked();
    let handle = model.read_with(cx, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("b"));
        assert_eq!(m.agent.staged_quotes_for_key("b"), 1);
        assert!(!m.agent.project_form_open());
        m.agent_window.unwrap()
    });
    let mut drawer = VisualTestContext::from_window(handle, cx);
    drawer.simulate_input("First letter");
    drawer.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.current_draft(), "First letter");
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn a_changed_thread_cannot_redirect_a_quote_and_escape_keeps_the_comment(cx: &mut TestAppContext) {
    let (model, mut win) = opened(cx);
    win.simulate_input("Keep my comment");
    win.simulate_keystrokes("ctrl-p end enter");
    win.run_until_parked();
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Button, "Change destination, Outline, Notes · /work/Notes")
            .is_some()
    );
    model.update(cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&json!({"event":"threads","threads":[]})).unwrap());
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(
                Role::Status,
                "The destination changed. Choose where to stage this quote."
            )
            .is_some()
    );
    win.simulate_keystrokes("escape ctrl-p");
    win.simulate_input("new notes");
    win.simulate_keystrokes("enter ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/work/Notes"));
        assert_eq!(m.agent.render_snapshot().staged_quotes[0].comment, "Keep my comment");
    });
}

#[test]
fn desktop_quotes_keep_the_exact_file_name_in_review_and_the_message() {
    use crate::agent::controller::{StagedQuote, compose_message_with_quotes};
    use crowbar_protocol::quote::QuoteMetadata;

    let path = "/work/Field  Maps/A  B.txt ";
    let metadata = QuoteMetadata {
        app: Some("com.crowbaros.Editor".into()),
        file_path: Some(path.into()),
        line_start: Some(12),
        line_end: Some(14),
        ..Default::default()
    };
    let source = super::enrich_quote_source(&metadata, &Default::default(), &[]).0;
    assert_eq!(source.review_label(), format!("Editor\n{path}:12-14"));
    assert_eq!(source.card_label(), "Editor · A  B.txt :12-14");
    let quote = StagedQuote {
        conversation: None,
        id: 1,
        preview: "Two  words".into(),
        markdown: "Two  words".into(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        source: Some(source),
        images: vec![],
    };
    assert_eq!(
        compose_message_with_quotes(std::slice::from_ref(&quote), ""),
        format!("From Editor (app_id: com.crowbaros.Editor, file: {path}:12-14):\n> Two  words")
    );
    let paths = "/work/A  B.txt\n/work/C.txt ";
    let files = StagedQuote {
        source: Some(QuoteSource {
            app_id: Some("com.crowbaros.Files".into()),
            ..Default::default()
        }),
        markdown: paths.into(),
        preview: paths.into(),
        ..quote
    };
    assert_eq!(
        compose_message_with_quotes(&[files], ""),
        "From Files (app_id: com.crowbaros.Files):\n> /work/A  B.txt\n> /work/C.txt "
    );
    for invalid in [
        "/work/A\nB.txt".into(),
        "x".repeat(crowbar_protocol::quote::MAX_PATH_CHARS + 1),
    ] {
        let metadata = QuoteMetadata {
            file_path: Some(invalid),
            ..metadata.clone()
        };
        let source = super::enrich_quote_source(&metadata, &Default::default(), &[]).0;
        assert!(source.file_path.is_none());
        assert!(!source.markdown_header().unwrap().contains("file:"));
    }
}

#[test]
fn a_native_selection_never_guesses_a_source_window_after_focus_leaves_the_app() {
    use crate::compositor::{Client, Snapshot};

    let app = "com.crowbaros.Editor";
    let metadata = crowbar_protocol::quote::QuoteMetadata {
        app: Some(app.into()),
        file_path: Some("/work/Notes/file.txt".into()),
        ..Default::default()
    };
    let mut snapshot = Snapshot {
        connected: true,
        clients: vec![Client {
            class: app.into(),
            address: "older".into(),
            ..Default::default()
        }],
        active: Client {
            class: "foot".into(),
            address: "terminal".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        super::enrich_quote_source(&metadata, &snapshot, &[])
            .0
            .window_id
            .is_none()
    );
    snapshot.active = Client {
        class: app.into(),
        address: "active".into(),
        ..Default::default()
    };
    snapshot.clients.push(snapshot.active.clone());
    let source = super::enrich_quote_source(&metadata, &snapshot, &[]).0;
    assert_eq!(source.window_id, None);
    assert_eq!(source.workspace, None);
    assert_eq!(source.file_path, metadata.file_path);
    let exact = crowbar_protocol::quote::QuoteMetadata {
        window_id: Some("older".into()),
        ..metadata.clone()
    };
    assert_eq!(
        super::enrich_quote_source(&exact, &snapshot, &[])
            .0
            .window_id
            .as_deref(),
        Some("older")
    );
    snapshot.clients.remove(0);
    assert_eq!(
        super::enrich_quote_source(&metadata, &snapshot, &[])
            .0
            .window_id
            .as_deref(),
        Some("active")
    );
}

#[gpui::test]
fn a_quote_can_be_staged_without_interrupting_a_running_clone(cx: &mut TestAppContext) {
    let model = with_draft(cx);
    let job = crate::tests::start_clone(&model, cx);
    let (model, mut win) = open_quote(model, cx);
    win.simulate_keystrokes("ctrl-p");
    win.simulate_input("new notes");
    win.simulate_keystrokes("enter ctrl-enter");
    win.run_until_parked();
    assert!(!job.cancelled());
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(
                Role::Status,
                "The drawer is busy. Stage the quote or try opening it again."
            )
            .is_some()
    );
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let target = model.read_with(cx, |m, _| {
        assert_eq!(m.agent.total_staged_quotes(), 1);
        assert_eq!(m.agent.current_draft(), "Keep these notes");
        m.agent.primary_quoted_target().unwrap()
    });
    cx.update(|cx| crate::drawer::open_to_target(&model, Some(target), "Virtual-1".into(), 1280., None, cx));
    assert!(!job.cancelled());
    model.read_with(cx, |m, _| assert_eq!(m.agent.state().cwd(), Some("/work/Manuscript")));
}

#[gpui::test]
fn a_narrow_quote_previews_each_image_and_can_remove_them_without_staging(cx: &mut TestAppContext) {
    use crowbar_protocol::quote::{MAX_IMAGES, QuoteRequest};
    let model = with_draft(cx);
    let pixels = image::RgbaImage::from_pixel(8, 6, image::Rgba([64, 96, 37, 255]));
    let images = (1..=MAX_IMAGES)
        .map(|i| crowbar_ui::quote::png(&pixels, &format!("Area {i}")).unwrap())
        .collect();
    let quote = crate::quote_intake::PreparedQuote::local(QuoteRequest::Submit {
        destination: None,
        text: None,
        images,
        metadata: Default::default(),
    })
    .unwrap();
    cx.update(|cx| super::show_prepared(&model, &quote, None, cx).unwrap());
    let mut win = VisualTestContext::from_window(cx.windows()[0], cx);
    win.simulate_resize(size(px(360.), px(480.)));
    win.run_until_parked();
    let scale = win.update(|w, _| w.scale_factor());
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for id in 1..=MAX_IMAGES {
        let control = tree.find(Role::Image, &format!("Area {id} · 8 × 6")).unwrap();
        let center = control.center_logical(scale).unwrap();
        assert!(!control.hidden && center.x > px(0.) && center.x < px(360.) && center.y < px(480.));
    }
    for id in (1..=MAX_IMAGES).rev() {
        click(&mut win, Role::Button, &format!("Remove image {id}"));
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(tree.controls.iter().filter(|c| c.role == Role::Image).count(), id - 1);
    }
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Status, "Nothing left to stage · Esc to close")
            .is_some()
    );
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_thread_hint_only_selects_an_available_destination_and_never_stages(cx: &mut TestAppContext) {
    use crowbar_protocol::quote::{QuoteDestination, QuoteRequest};
    let model = with_draft(cx);
    model.update(cx,|m,_|{
        m.agent.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"b","title":"Outline","project":"notes","cwd":"/work/Notes"},
            {"thread":"aside","title":"Word choices","cwd":"/work","parent":{"thread":"b","turn":2,"group":"g-1","task":"task-1","access":"files-only","independent":true}},
            {"thread":"old","title":"Archived","archived":true}
        ]})).unwrap());
    });
    let image = crowbar_ui::quote::png(&image::RgbaImage::new(8, 6), "Marked crop").unwrap();
    for id in ["b", "missing", "aside", "old"] {
        let request = QuoteRequest::Submit {
            destination: Some(QuoteDestination { thread: id.into() }),
            text: Some("Picked the second variant".into()),
            images: vec![image.clone()],
            metadata: Default::default(),
        };
        let quote = crate::quote_intake::PreparedQuote::local(request).unwrap();
        cx.update(|cx| super::show_prepared(&model, &quote, None, cx).unwrap());
        let mut win = VisualTestContext::from_window(cx.windows()[0], cx);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(
            !tree
                .controls
                .iter()
                .any(|c| c.name.starts_with("Change destination, Word choices")
                    || c.name.starts_with("Change destination, Archived"))
        );
        assert_eq!(
            tree.find(Role::Button, "Change destination, Outline, Notes · /work/Notes")
                .is_some(),
            id == "b"
        );
        assert_eq!(
            tree.find(
                Role::Status,
                "The requested thread is unavailable. Check the destination."
            )
            .is_some(),
            matches!(id, "missing" | "old")
        );
        assert_eq!(
            tree.find(
                Role::Status,
                "The requested thread can’t receive images. Check the destination."
            )
            .is_some(),
            id == "aside"
        );
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    }
}

fn pictured(cx: &mut TestAppContext, text: &str) -> (Entity<Model>, VisualTestContext) {
    let model = with_draft(cx);
    pictured_for(model, cx, text)
}

fn pictured_for(model: Entity<Model>, cx: &mut TestAppContext, text: &str) -> (Entity<Model>, VisualTestContext) {
    use crowbar_protocol::quote::QuoteRequest;
    let pixels = image::RgbaImage::from_pixel(8, 6, image::Rgba([64, 96, 37, 255]));
    let images = (1..=2)
        .map(|i| crowbar_ui::quote::png(&pixels, &format!("Area {i}")).unwrap())
        .collect();
    let quote = crate::quote_intake::PreparedQuote::local(QuoteRequest::Submit {
        destination: None,
        text: Some(text.into()),
        images,
        metadata: Default::default(),
    })
    .unwrap();
    cx.update(|cx| super::show_prepared(&model, &quote, None, cx).unwrap());
    let handle = cx
        .windows()
        .into_iter()
        .find(|w| w.downcast::<GlobalQuotePopover>().is_some())
        .unwrap();
    let win = VisualTestContext::from_window(handle, cx);
    win.simulate_resize(size(px(720.), px(575.)));
    win.run_until_parked();
    (model, win)
}

fn focused(win: &mut VisualTestContext, stop: crate::quote_card::Stop) -> bool {
    win.update(|w, cx| {
        let view = w.root::<GlobalQuotePopover>().unwrap().unwrap();
        view.read(cx).card.handle(stop, cx).is_focused(w)
    })
}

fn popover<R>(
    win: &mut VisualTestContext,
    change: impl FnOnce(&mut GlobalQuotePopover, &mut gpui::Window, &mut gpui::Context<GlobalQuotePopover>) -> R,
) -> R {
    let result = win.update(|w, cx| {
        let view = w.root::<GlobalQuotePopover>().unwrap().unwrap();
        view.update(cx, |popover, cx| {
            let result = change(popover, w, cx);
            cx.notify();
            result
        })
    });
    win.run_until_parked();
    result
}

fn offering(win: &mut VisualTestContext) {
    popover(win, |popover, _, _| {
        popover.snapshot = Some(super::OfferedSnapshot::Attached(
            crowbar_protocol::quote::QuoteOffer::VisibleImage,
        ));
    });
}

#[gpui::test]
fn tab_and_shift_tab_reach_the_comment_and_every_action_of_the_quote_window(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (model, mut win) = pictured(cx, "Selected passage");
    offering(&mut win);
    let order = [
        Stop::Comment,
        Stop::Cancel,
        Stop::Confirm,
        Stop::Open,
        Stop::Close,
        Stop::Destination,
        Stop::Attach,
        Stop::Picture(1),
        Stop::Picture(2),
        Stop::Comment,
    ];
    assert!(focused(&mut win, Stop::Comment));
    for stop in &order[1..] {
        win.simulate_keystrokes("tab");
        assert!(focused(&mut win, *stop), "Tab reaches {stop:?}");
    }
    for stop in order[..order.len() - 1].iter().rev() {
        win.simulate_keystrokes("shift-tab");
        assert!(focused(&mut win, *stop), "Shift+Tab reaches {stop:?}");
    }
    win.simulate_keystrokes("tab tab");
    assert!(focused(&mut win, Stop::Confirm));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 1);
}

#[gpui::test]
fn the_comment_takes_the_keys_back_when_the_focused_attach_row_goes_away(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (model, mut win) = pictured(cx, "Selected passage");
    offering(&mut win);
    win.simulate_keystrokes("shift-tab shift-tab shift-tab");
    assert!(focused(&mut win, Stop::Attach));
    popover(&mut win, |popover, _, _| popover.snapshot = None);
    assert!(focused(&mut win, Stop::Comment));
    win.simulate_input("Still here");
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
}

#[gpui::test]
fn stage_and_open_leave_the_keyboard_while_there_is_nothing_to_stage(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (model, mut win) = pictured(cx, "");
    win.simulate_keystrokes("tab tab");
    assert!(focused(&mut win, Stop::Confirm));
    popover(&mut win, |popover, w, cx| {
        popover.remove_image(1, w, cx);
        popover.remove_image(2, w, cx);
    });
    assert!(focused(&mut win, Stop::Comment));
    for stop in [Stop::Cancel, Stop::Close, Stop::Destination, Stop::Comment] {
        win.simulate_keystrokes("tab");
        assert!(focused(&mut win, stop), "Tab reaches {stop:?}");
    }
    win.simulate_keystrokes("enter ctrl-enter");
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
}

#[gpui::test]
fn escape_from_the_destinations_returns_to_where_they_were_opened(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (_, mut win) = opened(cx);
    win.simulate_keystrokes("shift-tab");
    assert!(focused(&mut win, Stop::Destination));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(popover(&mut win, |popover, _, _| popover.picker.is_some()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(focused(&mut win, Stop::Destination));
    win.simulate_keystrokes("tab ctrl-p");
    win.run_until_parked();
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(focused(&mut win, Stop::Comment));
}

#[gpui::test]
fn a_narrow_quote_window_gives_its_hint_a_line_above_the_actions(cx: &mut TestAppContext) {
    let (_, mut win) = pictured(cx, "Selected passage");
    win.simulate_resize(size(px(360.), px(575.)));
    win.run_until_parked();
    let hint = win.debug_bounds("quote-card-hint").unwrap();
    let field = win.debug_bounds("quote-card-comment").unwrap();
    let cancel = win.debug_bounds("quote-card-cancel").unwrap();
    assert!(hint.bottom() <= cancel.top(), "{hint:?} beside {cancel:?}");
    assert!(
        (hint.size.width - field.size.width).abs() < px(1.),
        "{hint:?} narrower than {field:?}"
    );
}

#[gpui::test]
fn the_from_line_shows_a_long_path_with_its_lines_in_full(cx: &mut TestAppContext) {
    let model = with_draft(cx);
    let source = QuoteSource {
        app_id: Some("com.crowbaros.Editor".into()),
        file_path: Some("/work/Manuscript/drafts/part-two/chapters/the-long-way-round/chapter-eleven.txt".into()),
        line_start: Some(12),
        line_end: Some(14),
        ..Default::default()
    };
    assert!(cx.update(|cx| open_quote_popover(
        &model,
        "Virtual-1".into(),
        (0, 0),
        super::QuoteContent {
            destination: None,
            text: "Selected passage".into(),
            source,
            images: Vec::new(),
            offer: None
        },
        cx
    )));
    let handle = cx
        .windows()
        .into_iter()
        .find(|w| w.downcast::<GlobalQuotePopover>().is_some())
        .unwrap();
    let mut win = VisualTestContext::from_window(handle, cx);
    win.simulate_resize(size(px(360.), px(575.)));
    win.run_until_parked();
    let from = win.debug_bounds("quote-card-source").unwrap();
    assert!(from.size.height >= px(3. * 18. - 0.5), "{from:?}");
}

#[gpui::test]
fn a_long_comment_in_the_quote_window_scrolls_inside_its_field_above_the_actions(cx: &mut TestAppContext) {
    let (model, mut win) = pictured(cx, "Selected passage");
    for line in 0..24 {
        win.simulate_input(&format!("Line {line} of a long comment"));
        win.simulate_keystrokes("shift-enter");
    }
    win.run_until_parked();
    let field = win.debug_bounds("quote-card-comment").unwrap();
    let cancel = win.debug_bounds("quote-card-cancel").unwrap();
    let open = win.debug_bounds("quote-card-open").unwrap();
    assert!(field.bottom() <= cancel.top(), "{field:?} covers {cancel:?}");
    assert!(open.bottom() <= px(575.));
    assert!(field.size.height < px(24. * 22.));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
}

#[gpui::test]
fn choosing_a_destination_returns_the_keyboard_to_the_comment(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (model, mut win) = opened(cx);
    let to = crowbar_ui::assert_window_tree(&mut win)
        .controls
        .iter()
        .find(|c| c.name.starts_with("Change destination"))
        .unwrap()
        .name
        .clone();
    click(&mut win, Role::Button, &to);
    assert!(popover(&mut win, |popover, _, _| popover.picker.is_some()));
    win.simulate_input("Outline");
    click(&mut win, Role::ListBoxOption, "Outline, Notes · /work/Notes");
    assert!(focused(&mut win, Stop::Comment));
    win.simulate_input("Typed after choosing");
    win.simulate_keystrokes("shift-tab enter enter");
    win.run_until_parked();
    assert!(focused(&mut win, Stop::Comment));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.update(cx, |m, _| {
        let id = m.agent.primary_quoted_target().unwrap();
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::Open(id)));
        assert_eq!(
            m.agent.render_snapshot().staged_quotes[0].comment,
            "Typed after choosing"
        );
    });
}

#[gpui::test]
fn enter_offers_destinations_that_take_images_while_stage_stays_disabled(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let model = with_draft(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"b","title":"Outline","project":"notes","cwd":"/work/Notes"},
            {"thread":"aside","title":"Word choices","cwd":"/work","parent":{"thread":"b","turn":2,"group":"g-1","task":"task-1","access":"files-only","independent":true}}
        ]})).unwrap());
    });
    let aside = model.read_with(cx, |m, _| {
        m.agent
            .quote_target_options()
            .into_iter()
            .find(|choice| choice.target == crate::agent::QuoteTarget::Thread("aside".into()))
            .unwrap()
    });
    let (model, mut win) = pictured_for(model, cx, "Selected passage");
    popover(&mut win, |popover, _, _| popover.destination = aside);
    for stop in [Stop::Cancel, Stop::Close, Stop::Destination] {
        win.simulate_keystrokes("tab");
        assert!(focused(&mut win, stop), "Tab reaches {stop:?}");
    }
    win.simulate_keystrokes("shift-tab shift-tab shift-tab enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        tree.find(Role::Status, "Choose a destination that accepts images.")
            .is_some()
    );
    assert!(tree.find(Role::ListBoxOption, "Outline, Notes · /work/Notes").is_some());
    assert!(!tree.controls.iter().any(|c| c.name.starts_with("Word choices")));
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
}

#[gpui::test]
fn clicking_attach_hands_the_keyboard_back_to_the_comment(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (_, mut win) = pictured(cx, "Selected passage");
    offering(&mut win);
    click(&mut win, Role::Button, "Remove visible image");
    assert!(focused(&mut win, Stop::Comment));
    assert!(popover(&mut win, |popover, _, _| popover.images.len() == 1));
}

#[gpui::test]
fn a_busy_attach_row_takes_no_keyboard(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (_, mut win) = pictured(cx, "Selected passage");
    popover(&mut win, |popover, _, _| {
        popover.snapshot = Some(super::OfferedSnapshot::Loading);
    });
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let (_, row) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Button && n.label() == Some("Preparing preview…"))
        .unwrap();
    assert!(!row.supports_action(gpui::AccessibleAction::Focus));
    click(&mut win, Role::Button, "Preparing preview…");
    assert!(!focused(&mut win, Stop::Attach));
    for stop in [Stop::Cancel, Stop::Close, Stop::Destination, Stop::Picture(1)] {
        win.simulate_keystrokes("tab");
        assert!(focused(&mut win, stop), "Tab reaches {stop:?}");
    }
}

fn to_row(win: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let scale = win.update(|w, _| w.scale_factor());
    crowbar_ui::assert_window_tree(win)
        .controls
        .iter()
        .find(|c| c.name.starts_with("Change destination"))
        .unwrap()
        .center_logical(scale)
        .unwrap()
}

fn options(win: &mut VisualTestContext) -> usize {
    crowbar_ui::assert_window_tree(win)
        .controls
        .iter()
        .filter(|c| c.role == Role::ListBoxOption)
        .count()
}

fn press(win: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>, click_count: usize) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    win.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count,
        first_mouse: false,
    });
    win.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count,
    });
    win.run_until_parked();
}

#[gpui::test]
fn a_click_on_to_then_escape_leaves_the_keyboard_in_the_comment(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (model, mut win) = opened(cx);
    let at = to_row(&mut win);
    press(&mut win, at, 1);
    assert!(popover(&mut win, |popover, _, _| popover.picker.is_some()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(focused(&mut win, Stop::Comment));
    win.simulate_input("Typed after the list");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.update(cx, |m, _| {
        let id = m.agent.primary_quoted_target().unwrap();
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::OpenDraft(id)));
        assert_eq!(
            m.agent.render_snapshot().staged_quotes[0].comment,
            "Typed after the list"
        );
    });
}

#[gpui::test]
fn a_double_click_on_to_leaves_the_keyboard_in_the_search_field(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (_, mut win) = opened(cx);
    let closed = to_row(&mut win);
    press(&mut win, closed, 1);
    assert!(popover(&mut win, |popover, _, _| popover.picker.is_some()));
    let all = options(&mut win);
    let open = to_row(&mut win);
    assert_ne!(open, closed);
    press(&mut win, open, 2);
    assert!(!focused(&mut win, Stop::Destination));
    assert!(popover(&mut win, |popover, _, _| popover.picker.is_some()));
    win.simulate_input("zzzz");
    win.run_until_parked();
    assert!(all > 0);
    assert_eq!(options(&mut win), 0);
}

#[gpui::test]
fn a_click_on_to_while_an_image_is_prepared_leaves_the_comment_focused(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (_, mut win) = pictured(cx, "Selected passage");
    popover(&mut win, |popover, _, _| {
        popover.snapshot = Some(super::OfferedSnapshot::Loading);
    });
    let at = to_row(&mut win);
    win.simulate_click(at, gpui::Modifiers::default());
    win.run_until_parked();
    assert!(popover(&mut win, |popover, _, _| popover.picker.is_none()));
    assert!(focused(&mut win, Stop::Comment));
}

#[gpui::test]
fn the_attach_row_keeps_the_keyboard_after_a_key_press(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (_, mut win) = pictured(cx, "Selected passage");
    offering(&mut win);
    win.simulate_keystrokes("shift-tab shift-tab shift-tab");
    assert!(focused(&mut win, Stop::Attach));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(popover(&mut win, |popover, _, _| popover.images.len() == 1));
    assert!(focused(&mut win, Stop::Attach));
    win.simulate_keystrokes("space");
    win.run_until_parked();
    assert!(popover(&mut win, |popover, _, _| popover.images.len() == 2));
    assert!(focused(&mut win, Stop::Attach));
}

fn aside_quote(cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    let model = with_draft(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"b","title":"Outline","project":"notes","cwd":"/work/Notes"},
            {"thread":"aside","title":"Word choices","cwd":"/work","parent":{"thread":"b","turn":2,"group":"g-1","task":"task-1","access":"files-only","independent":true}}
        ]})).unwrap());
    });
    let aside = model.read_with(cx, |m, _| {
        m.agent
            .quote_target_options()
            .into_iter()
            .find(|choice| choice.target == crate::agent::QuoteTarget::Thread("aside".into()))
            .unwrap()
    });
    let (model, mut win) = pictured_for(model, cx, "Selected passage");
    popover(&mut win, |popover, _, _| popover.destination = aside);
    (model, win)
}

fn nothing_offered(win: &mut VisualTestContext) {
    assert!(popover(win, |popover, _, _| popover.notice.is_none()
        && popover.picker.is_none()));
}

#[gpui::test]
fn enter_on_a_picture_quote_whose_thread_is_gone_says_the_destination_changed(cx: &mut TestAppContext) {
    let model = with_draft(cx);
    let outline = model.read_with(cx, |m, _| {
        m.agent
            .quote_target_options()
            .into_iter()
            .find(|choice| choice.target == crate::agent::QuoteTarget::Thread("b".into()))
            .unwrap()
    });
    let (model, mut win) = pictured_for(model, cx, "Selected passage");
    popover(&mut win, |popover, _, _| popover.destination = outline);
    model.update(cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&json!({"event":"threads","threads":[]})).unwrap());
    });
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        tree.find(
            Role::Status,
            "The destination changed. Choose where to stage this quote."
        )
        .is_some()
    );
    assert!(
        tree.find(Role::Status, "Choose a destination that accepts images.")
            .is_none()
    );
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
}

#[gpui::test]
fn enter_offers_nothing_on_a_locked_desktop_or_while_an_image_is_prepared(cx: &mut TestAppContext) {
    let (model, mut win) = aside_quote(cx);
    model.update(cx, |m, _| m.snapshot.locked = true);
    win.simulate_keystrokes("enter ctrl-enter");
    win.run_until_parked();
    nothing_offered(&mut win);
    model.update(cx, |m, _| m.snapshot.locked = false);
    popover(&mut win, |popover, _, _| {
        popover.snapshot = Some(super::OfferedSnapshot::Loading);
    });
    win.simulate_keystrokes("enter ctrl-enter");
    win.run_until_parked();
    nothing_offered(&mut win);
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
}

#[gpui::test]
fn tab_reaches_close_in_the_title_row_and_enter_closes_the_quote(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (model, mut win) = opened(cx);
    win.simulate_input("Not this one");
    win.simulate_keystrokes("tab tab tab tab");
    assert!(focused(&mut win, Stop::Close));
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(node.label(), Some("Close quote"));
    win.simulate_keystrokes("shift-tab tab");
    assert!(focused(&mut win, Stop::Close));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
}

#[gpui::test]
fn a_click_on_close_closes_without_taking_the_keyboard_first(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    let (model, mut win) = opened(cx);
    let scale = win.update(|w, _| w.scale_factor());
    let position = crowbar_ui::assert_window_tree(&mut win)
        .find(Role::Button, "Close quote")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    win.run_until_parked();
    assert!(focused(&mut win, Stop::Comment));
    assert!(!focused(&mut win, Stop::Close));
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
    win.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

struct Shown(Vec<(Role, String, gpui::Bounds<gpui::Pixels>)>);

impl Shown {
    fn of(win: &mut VisualTestContext) -> Self {
        let scale = win.update(|w, _| w.scale_factor());
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        Self(
            tree.nodes
                .iter()
                .filter_map(|(_, node)| {
                    let rect = node.bounds()?;
                    let bounds = gpui::Bounds::from_corners(
                        gpui::point(px(rect.x0 as f32 / scale), px(rect.y0 as f32 / scale)),
                        gpui::point(px(rect.x1 as f32 / scale), px(rect.y1 as f32 / scale)),
                    );
                    Some((node.role(), node.label().unwrap_or_default().to_owned(), bounds))
                })
                .collect(),
        )
    }

    fn all(&self, role: Role, name: &str) -> Vec<gpui::Bounds<gpui::Pixels>> {
        self.0
            .iter()
            .filter(|(found, label, _)| *found == role && label.starts_with(name))
            .map(|(_, _, bounds)| *bounds)
            .collect()
    }

    fn one(&self, role: Role, name: &str) -> gpui::Bounds<gpui::Pixels> {
        *self
            .all(role, name)
            .first()
            .unwrap_or_else(|| panic!("no {role:?} named {name}"))
    }
}

fn within(inner: gpui::Bounds<gpui::Pixels>, outer: gpui::Bounds<gpui::Pixels>) -> bool {
    inner.left() + px(0.5) >= outer.left()
        && inner.right() <= outer.right() + px(0.5)
        && inner.top() + px(0.5) >= outer.top()
        && inner.bottom() <= outer.bottom() + px(0.5)
}

fn whole_lines(height: gpui::Pixels, line: f32) -> Option<usize> {
    let lines = f32::from(height) / line;
    (lines >= 1. && (lines - lines.round()).abs() < 0.01).then_some(lines.round() as usize)
}

#[gpui::test]
fn the_quote_window_follows_the_text_size_without_overlap_or_clipping(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    use gpui::{Font, FontWeight, TextRun};

    let near = |a: gpui::Pixels, b: f32| (a - px(b)).abs() <= px(0.5);
    let mut smaller: Option<[gpui::Pixels; 3]> = None;
    for stop in [11, 13, 20] {
        let text = TextSize::new(stop).unwrap();
        let (line, holds) = (
            |designed: f32| text.scale(designed),
            |designed: f32| text.grow(designed),
        );
        let model = with_draft(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = text;
            m.themes = Some(catalog);
        });
        let (model, mut win) = pictured_for(model, cx, "Selected passage");
        offering(&mut win);
        let window = size(px(720.), px(1000.));
        win.simulate_resize(window);
        win.run_until_parked();

        let shown = Shown::of(&mut win);
        let dialog = shown.one(Role::Dialog, "Quote");
        let close = shown.one(Role::Button, "Close quote");
        let source = win.debug_bounds("quote-card-source").unwrap();
        let destination = shown.one(Role::Button, "Change destination");
        let attach = shown.one(Role::Button, "Remove visible image");
        let pictures = shown.all(Role::Image, "Area ");
        let comment = win.debug_bounds("quote-card-comment").unwrap();
        let hint = win.debug_bounds("quote-card-hint").unwrap();
        let buttons =
            ["quote-card-cancel", "quote-card-confirm", "quote-card-open"].map(|id| win.debug_bounds(id).unwrap());

        assert!(
            within(
                dialog,
                gpui::Bounds::new(gpui::point(px(14.), px(14.)), size(px(692.), px(972.)))
            ),
            "{stop}: {dialog:?}"
        );
        let title = holds(24.);
        assert_eq!(close.size, size(px(24.), px(24.)), "{stop}");
        assert!(
            near(close.center().y - dialog.top(), 13. + title / 2.),
            "{stop}: {close:?}"
        );
        assert!(
            near(source.top() - dialog.top(), 13. + title + 10.),
            "{stop}: {source:?}"
        );
        assert!(
            whole_lines(source.size.height, line(18.)).is_some(),
            "{stop}: {source:?}"
        );
        assert!(
            near(destination.top() - source.bottom(), 10.),
            "{stop}: {destination:?}"
        );
        assert!(
            near(destination.size.height, 16. + line(18.) + line(17.)),
            "{stop}: {destination:?}"
        );
        let quoted = attach.top() - destination.bottom() - px(10. + 12. + 10.);
        assert!(
            whole_lines(quoted, line(18.)).is_some_and(|lines| lines <= 4),
            "{stop}: {quoted:?} of quoted words between {destination:?} and {attach:?}"
        );
        assert_eq!(attach.size.height, px(holds(28.)), "{stop}");
        assert_eq!(pictures.len(), 2, "{stop}");
        for picture in &pictures {
            assert_eq!(picture.size, size(px(76.), px(56.)), "{stop}");
            assert!(near(picture.top() - attach.bottom(), 10.), "{stop}: {picture:?}");
            assert!(near(comment.top() - picture.bottom(), 10.), "{stop}: {comment:?}");
        }
        assert!(
            near(comment.size.height, 2. * (7. + 1.) + line(22.) + 6.),
            "{stop}: {comment:?}"
        );
        assert!(near(hint.top() - comment.bottom(), 10.), "{stop}: {hint:?}");
        assert!(near(hint.size.width, comment.size.width.into()), "{stop}: {hint:?}");
        assert!(
            whole_lines(hint.size.height, line(14.)).is_some_and(|lines| lines <= 2),
            "{stop}: {hint:?}"
        );
        let actions = holds(28.).max(2. * line(14.));
        assert!(
            near(dialog.bottom() - hint.bottom(), 10. + actions + 13.),
            "{stop}: {dialog:?} under {hint:?}"
        );
        for button in buttons {
            assert_eq!(button.size.height, px(holds(28.)), "{stop}");
            assert!(
                button.top() + px(0.5) >= hint.bottom() + px(10.) && button.bottom() <= dialog.bottom() - px(12.5),
                "{stop}: {button:?} under {hint:?} in {dialog:?}"
            );
        }
        let face = model.read_with(&win, |m, _| m.palette().interface.font());
        for (selector, words, designed, weight, around) in [
            ("quote-card-title", "Quote", 13., FontWeight::SEMIBOLD, 0.),
            ("quote-card-to", "To", 12., FontWeight::NORMAL, 0.),
            ("quote-card-cancel", "Cancel", 12., FontWeight::MEDIUM, 20.),
        ] {
            let run = TextRun {
                len: words.len(),
                font: Font { weight, ..face.clone() },
                ..Default::default()
            };
            let shaped = win.update(|w, _| {
                w.text_system()
                    .shape_line(words.into(), px(line(designed)), &[run], None)
                    .width()
            });
            let needed = shaped + px(around);
            let drawn = win.debug_bounds(selector).unwrap();
            assert!(
                (drawn.size.width - needed).abs() <= px(1.),
                "{selector} at {stop}: {drawn:?} for {needed:?}"
            );
            assert!(
                within(drawn, dialog),
                "{selector} at {stop}: {drawn:?} outside {dialog:?}"
            );
        }

        let mut parts = vec![close, source, destination, attach, comment, hint];
        parts.extend(pictures);
        parts.extend(buttons);
        for (index, part) in parts.iter().enumerate() {
            assert!(within(*part, dialog), "{stop}: {part:?} outside {dialog:?}");
            for other in &parts[index + 1..] {
                let shared = part.intersect(other);
                assert!(
                    shared.size.width <= px(0.5) || shared.size.height <= px(0.5),
                    "{stop}: {part:?} overlaps {other:?}"
                );
            }
        }
        let widths = buttons.map(|button| button.size.width);
        if let Some(before) = smaller.replace(widths) {
            assert!(
                widths.iter().zip(before).all(|(now, before)| *now > before),
                "{stop}: {widths:?} after {before:?}"
            );
        }

        let short = holds(575.);
        win.simulate_resize(size(px(720.), px(short)));
        for row in 0..24 {
            win.simulate_input(&format!("Line {row} of a long comment"));
            win.simulate_keystrokes("shift-enter");
        }
        win.run_until_parked();
        let dialog = Shown::of(&mut win).one(Role::Dialog, "Quote");
        let comment = win.debug_bounds("quote-card-comment").unwrap();
        let hint = win.debug_bounds("quote-card-hint").unwrap();
        assert!(
            dialog.top() >= px(13.5) && dialog.bottom() <= px(short - 13.5),
            "{stop}: {dialog:?} in {short}"
        );
        assert!(
            whole_lines(comment.size.height - px(2. * (7. + 1.) + 6.), line(22.)).is_some_and(|lines| lines > 1),
            "{stop}: {comment:?}"
        );
        assert!(
            hint.top() + px(0.5) >= comment.bottom() + px(10.),
            "{stop}: {hint:?} under {comment:?}"
        );
        for id in ["quote-card-cancel", "quote-card-confirm", "quote-card-open"] {
            let button = win.debug_bounds(id).unwrap();
            assert!(
                button.top() + px(0.5) >= hint.bottom() + px(10.) && button.bottom() <= dialog.bottom() - px(12.5),
                "{stop}: {id} {button:?} under {hint:?} in {dialog:?}"
            );
        }

        win.simulate_keystrokes("ctrl-p");
        win.run_until_parked();
        let shown = Shown::of(&mut win);
        let dialog = shown.one(Role::Dialog, "Quote");
        let list = shown.one(Role::ListBox, "Quote destination");
        let choices = shown.all(Role::ListBoxOption, "");
        assert!(
            dialog.top() >= px(13.5) && dialog.bottom() <= px(short - 13.5),
            "{stop}: {dialog:?} in {short}"
        );
        assert!(
            within(list, dialog) && list.size.height <= px(holds(270.)),
            "{stop}: {list:?} in {dialog:?}"
        );
        assert!(choices.len() > 1, "{stop}: {choices:?}");
        let choice = 2. * (5. + 1.) + line(18.) + line(17.);
        assert!(
            choices.iter().any(|shown| near(shown.size.height, choice)),
            "{stop}: no choice {choice} tall in {choices:?}"
        );
        for (index, shown) in choices.iter().enumerate() {
            assert!(
                within(*shown, list) && shown.size.height <= px(choice + 0.5),
                "{stop}: {shown:?} in {list:?}"
            );
            for other in &choices[index + 1..] {
                assert!(
                    shown.bottom() <= other.top() + px(0.5) || other.bottom() <= shown.top() + px(0.5),
                    "{stop}: {shown:?} overlaps {other:?}"
                );
            }
        }
        win.simulate_keystrokes("escape escape");
        win.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.active_popover.is_none()), "{stop}");
    }
}

#[gpui::test]
fn shared_conversation_folders_identify_and_filter_each_project_by_its_primary_folder(cx: &mut TestAppContext) {
    let model = with_draft(cx);
    model.update(cx, |m, _| {
        for event in [
            json!({"event":"projects","projects":[
                {"id":"book","name":"Book","primary":"/north/Book","folders":["/shared"]},
                {"id":"notes","name":"Book","primary":"/south/Book","folders":["/shared"]}
            ]}),
            json!({"event":"threads","threads":[
                {"thread":"a","project":"book","conversation":true,"cwd":"/shared"},
                {"thread":"b","project":"notes","conversation":true,"cwd":"/shared"}
            ]}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (model, mut win) = open_quote(model, cx);
    win.simulate_keystrokes("ctrl-p");
    win.simulate_input("conversation");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for root in ["north", "south"] {
        let name = format!("Project conversation in Book, /{root}/Book · /shared");
        assert!(tree.find(Role::ListBoxOption, &name).is_some(), "{name}");
    }
    win.simulate_input(" /south/Book");
    win.simulate_keystrokes("enter ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("b"));
        assert_eq!(m.agent.staged_conversation("b"), Some("notes"));
        assert_eq!(m.agent.staged_quotes_for_key("a"), 0);
        assert!(!m.agent.state().sending());
    });
}
