use super::*;
use crate::agent::controller::CloneStep;
use crate::events::{self, Event};
use crate::launcher_client::LauncherClient;
use crowbar_actions::{
    ActionError,
    git::{CloneField, CloneRefusal},
};
use crowbar_ipc::line::{read_bounded_line, write_json_line};
use crowbar_protocol::launcher::{GitCloneReply, MAX_SHELL_REQUEST_BYTES, Reply};
use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn bare_repository(source: &std::path::Path) {
    assert!(
        Command::new("git")
            .args(["init", "--bare", "-q", "--template="])
            .arg(source)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
            .status
            .success()
    );
}

fn launcher(
    model: &Entity<crate::model::Model>,
    dir: &Path,
    cx: &mut TestAppContext,
) -> (UnixListener, events::Receiver) {
    let (tx, rx) = events::channel();
    let socket = dir.join("shell.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    model.update(cx, |m, _| {
        m.launcher_client = LauncherClient::with_socket(socket);
        m.tx = tx;
    });
    (listener, rx)
}

fn accepted(listener: &UnixListener) -> (UnixStream, Value) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let timeout = Timespec::try_from(Duration::from_secs(30)).unwrap();
    assert_eq!(
        poll(&mut [PollFd::new(listener, PollFlags::IN)], Some(&timeout)).unwrap(),
        1
    );
    let (socket, _) = listener.accept().unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let line = read_bounded_line(&socket, MAX_SHELL_REQUEST_BYTES).unwrap();
    (socket, serde_json::from_str(&line).unwrap())
}

fn launcher_request(listener: &UnixListener, remote: &Path, destination: &Path) -> UnixStream {
    let (socket, request) = accepted(listener);
    assert_eq!(
        request,
        json!({"op":"clone_repository","args":{"remote":remote,"destination":destination}})
    );
    socket
}

fn refuse(socket: &mut UnixStream, refusal: CloneRefusal) {
    write_json_line(socket, &Reply::<GitCloneReply>::Refused(json!(refusal))).unwrap();
}

fn worker_event(rx: &events::Receiver) -> AgentEvent {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(Event::Agent(event)) = rx.try_recv() {
            return *event;
        }
        assert!(Instant::now() < deadline, "The clone worker did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn finish_worker(view: &Entity<AgentSurface>, win: &mut VisualTestContext, rx: &events::Receiver) {
    let event = worker_event(rx);
    assert!(matches!(event, AgentEvent::CloneFinished(..)));
    apply_event(view, win, event);
}

fn finish_check(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    (listener, rx): (&UnixListener, &events::Receiver),
) {
    let (mut socket, mut request) = accepted(listener);
    assert_eq!(request["op"], "check_clone");
    let home = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.project().browse_home.clone().unwrap()
    });
    let args = serde_json::from_value(request["args"].take()).unwrap();
    let reply = match crowbar_actions::git::check_clone_destination(&args, Path::new(&home)) {
        Ok(plan) => Reply::Accepted(plan),
        Err(error) => Reply::Refused(json!(error)),
    };
    write_json_line(&mut socket, &reply).unwrap();
    let event = worker_event(rx);
    assert!(matches!(event, AgentEvent::CloneChecked(..)));
    apply_event(view, win, event);
}

fn home() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    (dir, home)
}

fn apply_event(view: &Entity<AgentSurface>, win: &mut VisualTestContext, event: AgentEvent) {
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let effects = v.model.update(cx, |m, _| m.agent.handle_event(event));
            v.apply_effects(effects, Some(w), cx);
        });
    });
    win.run_until_parked();
}

#[gpui::test]
fn clone_validates_remote_privately_before_showing_the_exact_destination(cx: &mut TestAppContext) {
    bind(cx);
    let (_dir, home) = home();
    std::fs::create_dir(home.join("Writing")).unwrap();
    let model = new_thread_before_inventory(cx);
    let (listener, rx) = launcher(&model, &home, cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, json!({"reply":"projects","home":home,"projects":[]}));
    win.simulate_input("Keep this");
    win.simulate_keystrokes("ctrl-p down down enter");
    assert!(has(win, Role::Dialog, "Clone a Git repository"));
    assert!(has(win, Role::PasswordInput, "Git remote"));
    assert!(has(win, Role::TextInput, "Parent folder"));
    assert!(has(win, Role::TextInput, "Project name"));
    win.update(|w, cx| assert!(view.read(cx).clone_fields().remote.focus_handle(cx).is_focused(w)));
    win.simulate_input("https://name:private@example.org/Book");
    win.simulate_keystrokes("enter");
    win.update(|_, cx| {
        assert!(view.read(cx).clone_fields().remote.read(cx).is_masked());
        assert!(model.read(cx).agent.project().name.is_empty());
        assert!(!format!("{:?}", model.read(cx).agent.project()).contains("private"));
    });
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.value().is_some_and(|s| s.contains("private"))
                || n.label().is_some_and(|s| s.contains("private")))
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Review clone") && n.is_disabled())
    );
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("https://example.org/team/Book.git");
    win.update(|_, cx| {
        assert!(!view.read(cx).clone_fields().remote.read(cx).is_masked());
        assert_eq!(view.read(cx).clone_fields().parent.read(cx).text(), "~/Projects");
        assert_eq!(view.read(cx).project_name_input.read(cx).text(), "Book");
    });
    assert!(has(win, Role::Label, "Clone to ~/Projects/Book"));
    win.simulate_keystrokes("tab");
    win.update(|w, cx| assert!(view.read(cx).clone_fields().parent.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("~/Writing");
    win.simulate_keystrokes("tab tab");
    win.update(|w, cx| assert!(view.read(cx).project_name_input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("Reading copy");
    assert!(has(win, Role::Label, "Clone to ~/Writing/Reading copy"));
    win.simulate_keystrokes("enter enter");
    finish_check(&view, win, (&listener, &rx));
    assert!(rx.is_empty());
    assert!(has(win, Role::Button, "Clone and open"));
    assert!(has(win, Role::Label, "Git remote: https://example.org/team/Book.git"));
    assert!(has(
        win,
        Role::Label,
        &format!("Destination folder: {}", home.join("Writing/Reading copy").display())
    ));
    win.simulate_keystrokes("escape");
    win.update(|w, cx| assert!(view.read(cx).clone_fields().remote.focus_handle(cx).is_focused(w)));
    assert!(model.read_with(win, |m, _| m.agent.project().folder == "~/Writing/Reading copy"));
    win.simulate_keystrokes("escape escape");
    win.update(|w, cx| {
        assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
        assert!(view.read(cx).clone_fields().remote.read(cx).is_empty());
    });
    win.simulate_input(" draft");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Keep this draft"
    );
}

#[gpui::test]
fn the_drawer_never_clones_as_the_shell_when_the_launcher_is_unavailable(cx: &mut TestAppContext) {
    bind(cx);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("Book.git");
    bare_repository(&source);
    let model = before_first_model(cx);
    let (tx, rx) = events::channel();
    model.update(cx, |m, _| m.tx = tx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, json!({"reply":"projects","home":dir.path(),"projects":[]}));
    win.simulate_keystrokes("ctrl-p down down enter");
    win.simulate_input(source.to_str().unwrap());
    win.simulate_keystrokes("enter");
    let unchecked = worker_event(&rx);
    assert!(matches!(unchecked, AgentEvent::CloneChecked(..)));
    apply_event(&view, win, unchecked);
    assert!(has(
        win,
        Role::Alert,
        "Could not check the folder with the launcher service. Try again."
    ));
    assert!(has(win, Role::Button, "Review clone"));
    let model = view.read_with(win, |v, _| v.model.clone());
    let (listener, rx) = launcher(&model, dir.path(), win);
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    drop(listener);
    assert!(has(
        win,
        Role::Label,
        "~/Projects does not exist yet, so it will be created too."
    ));
    win.simulate_keystrokes("ctrl-enter");
    finish_worker(&view, win, &rx);
    assert!(!dir.path().join("Projects").exists());
    assert!(model.read_with(win, |m, _| {
        let project = m.agent.project();
        !project.saving
            && project.error.as_deref().is_some_and(|s| s.contains("launcher"))
            && project.folder == "~/Projects/Book"
            && project.saved.is_empty()
    }));
}

#[gpui::test]
fn clone_retries_through_the_launcher_and_opens_the_reviewed_folder(cx: &mut TestAppContext) {
    bind(cx);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("Book.git");
    let target = dir.path().join("Projects/Book");
    let model = new_thread_before_inventory(cx);
    let (listener, rx) = launcher(&model, dir.path(), cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., true, cx));
    win.simulate_resize(size(px(1080.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, json!({"reply":"projects","home":dir.path(),"projects":[]}));
    win.simulate_input("Preserve this");
    click_drawer_control(&view, win, "add-project");
    click_drawer_control(&view, win, "project-source:clone");
    win.simulate_input(source.to_str().unwrap());
    click_drawer_control(&view, win, "project-clone-review");
    finish_check(&view, win, (&listener, &rx));
    assert!(has(
        win,
        Role::Label,
        &format!("Destination folder: {}", target.display())
    ));
    assert!(!target.exists() && rx.is_empty());
    click_drawer_control(&view, win, "project-clone-confirm");
    assert!(has(win, Role::Button, "Cancel clone"));
    refuse(
        &mut launcher_request(&listener, &source, &target),
        CloneField::Remote.refuses(ActionError::io("Git could not clone this repository.")),
    );
    finish_worker(&view, win, &rx);
    assert!(!target.exists());
    assert!(model.read_with(win, |m, _| m.agent.project().error.is_some()
        && m.agent.project().folder == "~/Projects/Book"));
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    win.simulate_keystrokes("ctrl-enter");
    let mut retry = launcher_request(&listener, &source, &target);
    write_json_line(
        &mut retry,
        &json!({"ok":true,"identity":"2:8:42","destination":"/another/folder"}),
    )
    .unwrap();
    finish_worker(&view, win, &rx);
    assert!(model.read_with(win, |m, _| matches!(
        &m.agent.project().panel,
        ProjectPanel::Clone(CloneStep::Cloned(checkout)) if Path::new(&checkout.destination) == target && checkout.identity.0 == "2:8:42"
    ) && m.agent.project().saving));
    let message = "The cloned folder moved or was replaced.";
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"project-error","message":message}),
    );
    assert!(has(win, Role::Alert, message));
    assert!(has(win, Role::Button, "Open project"));
    assert!(has(win, Role::Label, "Enter open · Esc back"));
    win.simulate_keystrokes("enter");
    assert!(model.read_with(win, |m, _| m.agent.project().saving));
    assert!(has(win, Role::Button, "Opening project…"));
    assert!(has(win, Role::Label, "Esc back"));
    assert!(!has(win, Role::Label, "Enter open · Esc back"));
    deliver(&view, win, json!({"reply":"project-saved","project":"clone"}));
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"clone","name":"Book","primary":target}]}),
    );
    assert!(has(win, Role::Label, &format!("Primary folder: {}", target.display())));
    assert!(model.read_with(win, |m, _| {
        m.agent.project().panel == ProjectPanel::Inspect("clone".into())
            && m.agent.current_draft() == "Preserve this"
            && m.agent.state().thread().is_none()
            && !m.agent.state().sending()
    }));
    click_drawer_control(&view, win, "project-close");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-n");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert!(model.read_with(win, |m, _| m.agent.current_draft().is_empty()
        && !m.agent.state().sending()));
}

#[gpui::test]
fn clone_review_offers_confirmation_only_when_lever_is_available(cx: &mut TestAppContext) {
    bind(cx);
    let (_dir, home) = home();
    let model = before_first_model(cx);
    let (listener, rx) = launcher(&model, &home, cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, json!({"reply":"projects","home":home,"projects":[]}));
    win.simulate_keystrokes("ctrl-p down down enter");
    win.simulate_input("https://example.org/Book.git");
    apply_event(&view, win, AgentEvent::Disconnected);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, review) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Review clone"))
        .unwrap();
    assert!(!review.is_disabled());
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    let check = |win: &mut VisualTestContext, enabled: bool| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, button) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Clone and open"))
            .unwrap();
        assert_eq!(button.is_disabled(), !enabled);
        assert_eq!(button.keyboard_shortcut(), enabled.then_some("Control+Enter"));
        assert_eq!(has(win, Role::Label, "Ctrl+Enter clone · Esc edit"), enabled);
        assert_eq!(has(win, Role::Label, "Esc edit"), !enabled);
    };
    check(win, false);
    apply_event(&view, win, connected_before_first_model());
    check(win, true);
    apply_event(&view, win, AgentEvent::Disconnected);
    check(win, false);
    win.simulate_keystrokes("ctrl-enter");
    assert!(!model.read_with(win, |m, _| m.agent.project().saving));
    apply_event(&view, win, connected_before_first_model());
    check(win, true);
}

#[gpui::test]
fn the_cloned_folder_offers_enter_only_when_lever_can_open_it(cx: &mut TestAppContext) {
    bind(cx);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("Book.git");
    let target = dir.path().join("Projects/Book");
    let model = before_first_model(cx);
    let (listener, rx) = launcher(&model, dir.path(), cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, json!({"reply":"projects","home":dir.path(),"projects":[]}));
    win.simulate_keystrokes("ctrl-p down down enter");
    win.simulate_input(source.to_str().unwrap());
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    win.simulate_keystrokes("ctrl-enter");
    let mut socket = launcher_request(&listener, &source, &target);
    apply_event(&view, win, AgentEvent::Disconnected);
    write_json_line(&mut socket, &json!({"ok":true,"identity":"2:8:42"})).unwrap();
    finish_worker(&view, win, &rx);
    let check = |win: &mut VisualTestContext, enabled: bool| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let node = |name: &str| &tree.nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap().1;
        let button = node("Open project");
        assert_eq!(button.is_disabled(), !enabled);
        assert_eq!(button.keyboard_shortcut(), enabled.then_some("Enter"));
        let footer = node(if enabled { "Enter open · Esc back" } else { "Esc back" })
            .bounds()
            .unwrap();
        assert!(footer.y0 >= button.bounds().unwrap().y1);
        assert!(footer.width() > 0. && footer.height() > 0.);
        let dialog = node("Clone a Git repository").bounds().unwrap();
        let scale = win.update(|window, _| f64::from(window.scale_factor()));
        assert!(footer.x0 >= dialog.x0 && footer.x1 <= dialog.x1 && footer.y1 <= dialog.y1);
        assert!(
            footer.x0 >= 0. && footer.x1 <= 360. * scale && footer.y1 <= 480. * scale,
            "{footer:?} at {scale}"
        );
        assert!(!tree.nodes.iter().any(|(_, n)| {
            [n.label(), n.value()]
                .into_iter()
                .flatten()
                .any(|text| text.contains("2:8:42"))
        }));
    };
    check(win, false);
    win.simulate_keystrokes("enter");
    assert!(!model.read_with(win, |m, _| m.agent.project().saving));
    apply_event(&view, win, connected_before_first_model());
    check(win, true);
    win.simulate_keystrokes("escape");
    assert!(model.read_with(win, |m, _| m.agent.project().panel == ProjectPanel::Add));
    assert!(rx.is_empty());
}

#[gpui::test]
fn clone_before_model_setup_cancels_running_git_and_leaves_an_occupied_folder_alone(cx: &mut TestAppContext) {
    use std::fs;

    bind(cx);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("Wait.git");
    let occupied = dir.path().join("Occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("keep"), "Original").unwrap();
    let model = before_first_model(cx);
    let (listener, rx) = launcher(&model, dir.path(), cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, json!({"reply":"projects","home":dir.path(),"projects":[]}));
    win.simulate_keystrokes("ctrl-p down down enter");
    click_drawer_control(&view, win, "project-clone-remote");
    win.simulate_input(source.to_str().unwrap());
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    win.simulate_keystrokes("ctrl-enter");
    let mut running = launcher_request(&listener, &source, &dir.path().join("Projects/Wait"));
    assert!(!dir.path().join("Projects").exists());
    assert!(has(win, Role::Status, "Cloning repository…"));
    click_drawer_control(&view, win, "project-clone-cancel");
    assert!(has(win, Role::Status, "Cancelling…"));
    assert_eq!(running.read(&mut [0]).unwrap(), 0);
    assert!(rx.is_empty());
    refuse(
        &mut running,
        CloneField::Remote.refuses(ActionError::unavailable("Clone cancelled. You can try again.")),
    );
    finish_worker(&view, win, &rx);
    assert!(has(win, Role::Status, "Clone cancelled. You can try again."));
    assert!(!has(win, Role::Alert, "Clone cancelled. You can try again."));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    win.update(|w, cx| assert!(view.read(cx).clone_fields().remote.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("tab ctrl-a");
    win.simulate_input(dir.path().to_str().unwrap());
    win.simulate_keystrokes("tab tab ctrl-a");
    win.simulate_input("Occupied");
    assert!(!has(win, Role::Status, "Clone cancelled. You can try again."));
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    let taken = format!(
        "{} already exists. Choose another name or open the existing folder.",
        occupied.display()
    );
    assert!(has(win, Role::Alert, &taken));
    win.update(|w, cx| assert!(view.read(cx).project_name_input.focus_handle(cx).is_focused(w)));
    assert!(model.read_with(win, |m, _| {
        let agent = &m.agent;
        agent.project().error.as_deref().unwrap().contains("already exists")
            && agent.project().saved.is_empty()
            && !agent.project().saving
            && !agent.state().harness_started()
            && agent.state().threads().is_empty()
    }));
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let bounds = |id| frame.controls.iter().find(|(name, _, _)| name == id).unwrap().1;
        let error = bounds("project-clone-error");
        let remote = bounds("project-clone-remote");
        let destination = bounds("project-parent");
        let review = bounds("project-clone-review");
        let name = bounds("project-name");
        assert!(name.bottom() <= error.top(), "{name:?} {error:?}");
        assert!(remote.bottom() <= destination.top(), "{remote:?} {destination:?}");
        assert!(
            destination.bottom() <= review.top() && review.bottom() <= px(480.),
            "{destination:?} {review:?}"
        );
    });
    assert_eq!(fs::read_to_string(occupied.join("keep")).unwrap(), "Original");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&occupied).unwrap().count(), 1);
}

#[gpui::test]
fn the_short_drawer_can_review_long_addresses_by_keyboard_and_return_to_the_editable_fields(cx: &mut TestAppContext) {
    bind(cx);
    let (_dir, home) = home();
    let model = before_first_model(cx);
    let (listener, rx) = launcher(&model, &home, cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, json!({"reply":"projects","home":home,"projects":[]}));
    let remote = format!("https://example.org/{}/Book.git", "book".repeat(250));
    let parent = home.join("drawings/".repeat(50));
    std::fs::create_dir_all(&parent).unwrap();
    let parent = parent.to_str().unwrap().trim_end_matches('/');
    let folder = format!("{parent}/Book");
    win.simulate_keystrokes("ctrl-p down down enter");
    win.simulate_input(&remote);
    win.simulate_keystrokes("tab ctrl-a");
    win.simulate_input(parent);
    win.simulate_keystrokes("enter");
    finish_check(&view, win, (&listener, &rx));
    assert!(has(win, Role::Label, &format!("Git remote: {remote}")));
    let shown = model.read_with(win, |m, _| match &m.agent.project().panel {
        ProjectPanel::Clone(CloneStep::Review(plan)) => plan.args.destination.clone(),
        _ => String::new(),
    });
    assert_eq!(shown, folder);
    assert!(has(win, Role::Label, &format!("Destination folder: {folder}")));
    let scroll = view.read_with(win, |v, _| v.clone_fields().review_scroll.clone());
    assert!(scroll.max_offset().y > scroll.bounds().size.height);
    win.simulate_keystrokes("pagedown");
    assert!(scroll.offset().y < px(0.));
    win.simulate_keystrokes("pageup");
    assert_eq!(scroll.offset().y, px(0.));
    win.simulate_keystrokes("end");
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    click_drawer_control(&view, win, "project-clone-edit");
    assert_eq!(scroll.offset().y, px(0.));
    win.update(|w, cx| {
        let fields = view.read(cx).clone_fields();
        assert!(fields.remote.focus_handle(cx).is_focused(w));
        assert_eq!(fields.remote.read(cx).text(), remote);
        assert_eq!(fields.parent.read(cx).text(), parent);
    });
    assert!(!model.read_with(win, |m, _| m.agent.project().saving));
}
