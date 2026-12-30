// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::controller::{BriefPlace, DraftRecovery, NoteAction, RetryChoice};
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::NoteKind;

const LOG_LINE: f32 = 17.;
const LOG_INSET: f32 = 6.;

pub(super) fn log_size(column: f32, viewport: Pixels, p: Palette) -> Size<Pixels> {
    let line = p.mono.line(LOG_LINE);
    let fewest = (4. * LOG_LINE / f32::from(line)).ceil();
    let lines = ((viewport - p.grow(240.)) / p.interface.line(60.))
        .floor()
        .clamp(fewest, 10.);
    size(px(column), line * lines)
}

pub(super) fn overflow(scroll: ScrollHandle, background: u32, p: Palette, fade_bottom: bool) -> impl IntoElement {
    const FADE: f32 = 12.;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let hidden = scroll.max_offset().y;
            let offset = scroll.offset().y;
            let Some((top, height)) = crate::ui::scroll_thumb(bounds.size.height.into(), hidden.into(), offset.into())
            else {
                return;
            };
            if fade_bottom && bounds.size.height >= px(4. * FADE) && hidden + offset > px(1.) {
                let fade = Bounds::new(
                    point(bounds.left(), bounds.bottom() - px(FADE)),
                    size(bounds.size.width, px(FADE)),
                );
                window.paint_quad(fill(
                    fade,
                    linear_gradient(
                        180.,
                        linear_color_stop(rgba(background << 8), 0.),
                        linear_color_stop(rgb(background), 1.),
                    ),
                ));
            }
            let thumb = Bounds::new(
                point(bounds.right() - px(8.), bounds.top() + px(top)),
                size(px(4.), px(height)),
            );
            window.paint_quad(fill(thumb, rgb(style::mix(background, p.text, 0.45))).corner_radii(px(2.)));
        },
    )
    .absolute()
    .inset_0()
}

pub(super) fn scroll_panel(
    body: Stateful<Div>,
    scroll: ScrollHandle,
    line: Pixels,
    p: Palette,
    focus: Option<&FocusHandle>,
) -> Div {
    let keys = scroll.clone();
    let content = body.track_scroll(&scroll).min_h_0().rounded(px(style::RADIUS_S)).when(
        scroll.max_offset().y > px(1.),
        |body| {
            body.tab_index(0)
                .when_some(focus, InteractiveElement::track_focus)
                .focus(move |s| {
                    s.shadow(vec![
                        BoxShadow::new(px(0.), px(0.), rgb(p.focus).into())
                            .spread_radius(px(1.))
                            .inset(),
                    ])
                })
                .on_key_down(move |event, window, cx| {
                    if event.keystroke.modifiers == Modifiers::default()
                        && super::super::reading::scroll_by_key(&keys, &event.keystroke.key, line)
                    {
                        cx.stop_propagation();
                        window.refresh();
                    }
                })
        },
    );
    div()
        .relative()
        .w_full()
        .min_h_0()
        .flex()
        .flex_col()
        .child(content)
        .child(overflow(scroll, style::block_fill(p), p, true))
}

/// Background, border, and text colors for a drawer button across its default,
/// keyboard-focused, and hovered states. Primary buttons keep their accent fill
/// under focus and hover so `on_accent` text never loses contrast against a
/// dark surface background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ButtonColors {
    pub(crate) bg: Option<u32>,
    pub(crate) border: Option<u32>,
    pub(crate) text: u32,
    pub(crate) focus_bg: Option<u32>,
    pub(crate) focus_border: u32,
    pub(crate) hover_bg: Option<u32>,
    pub(crate) hover_opacity: Option<f32>,
}

pub(crate) fn button_colors(p: Palette, primary: bool) -> ButtonColors {
    if primary {
        ButtonColors {
            bg: Some(p.accent),
            border: Some(p.accent),
            text: p.on_accent,
            focus_bg: Some(p.accent),
            focus_border: style::primary_focus(p),
            hover_bg: None,
            hover_opacity: Some(0.9),
        }
    } else {
        ButtonColors {
            bg: None,
            border: None,
            text: p.text,
            focus_bg: Some(p.surface),
            focus_border: p.focus,
            hover_bg: Some(p.surface),
            hover_opacity: None,
        }
    }
}

/// The name of the control an action is behind, on the shell's control
/// socket.
pub(super) fn control_id(action: &ThreadAction) -> String {
    match action {
        ThreadAction::BackFromSide => "side-back".into(),
        ThreadAction::SideChoices(page) => {
            page.map_or_else(|| "hide-side-threads".into(), |page| format!("side-threads:{page}"))
        }
        ThreadAction::Side { quote: None, .. } => "side".into(),
        ThreadAction::Side { quote: Some(_), .. } => "ask-in-side".into(),
        ThreadAction::AddToConversation { .. } => "add-to-conversation".into(),
        ThreadAction::Fork { thread, point } => format!("fork:{thread}:{}", point.turn),
        ThreadAction::EditMessage { thread, point } => format!("edit-message:{thread}:{}", point.turn),
        ThreadAction::CopyMessage { thread, point } => format!("copy-message:{thread}:{}", point.turn),
        ThreadAction::OpenOrigin { thread, point } => format!("fork-origin:{thread}:{}", point.turn),
        ThreadAction::WorkFolder(action) => {
            use crate::agent::controller::FolderAction;
            use crowbar_protocol::lever::CopyStart;
            match action {
                FolderAction::Integrate(choice) => {
                    use crate::agent::controller::IntegrationChoice::*;
                    match choice {
                        Copy(id) => format!("compare-copy:{id}"),
                        Compare => "compare-copies".into(),
                        Keep(id) => format!("keep-change:{id}"),
                        Preview => "preview-selection".into(),
                        Reselect => "edit-selection".into(),
                        Apply(_) => "apply-selection".into(),
                        History(None) => "saved-results".into(),
                        History(Some(_)) => "earlier-results".into(),
                        Review(point) => format!("integration:{point}"),
                        Recover { .. } => "recover-selection".into(),
                        Check { script, .. } => format!("check-integration:{script}"),
                    }
                }
                FolderAction::Manage => "manage-copies".into(),
                FolderAction::Compare { group, .. } => format!("compare-versions:{group}"),
                FolderAction::RefreshVersions => "check-versions".into(),
                FolderAction::ToggleVersion { task, .. } => format!("choose-version:{task}"),
                FolderAction::OpenVersion { task, .. } => format!("open-version:{task}"),
                FolderAction::SaveVersions { .. } => "save-versions".into(),
                FolderAction::Review(target) => match target {
                    crowbar_protocol::lever::ReviewCopies::Project { .. } => "review-copies".into(),
                    crowbar_protocol::lever::ReviewCopies::Copy { id, .. } => format!("review-copy:{id}"),
                    crowbar_protocol::lever::ReviewCopies::Task { task } => format!("review-task-copy:{task}"),
                    crowbar_protocol::lever::ReviewCopies::Group { group } => format!("review-group-copies:{group}"),
                },
                FolderAction::ConfirmRemoval { discard, .. } => {
                    if *discard { "discard-copy-work" } else { "remove-copies" }.into()
                }
                FolderAction::Show | FolderAction::ShowFork => "work-folder".into(),
                FolderAction::More => "copy-more".into(),
                FolderAction::Branches => "copy-branches".into(),
                FolderAction::Root(folder) => format!("work-root:{folder}"),
                FolderAction::Folder => "work-in-folder".into(),
                FolderAction::Create(CopyStart::Current) => "copy-new:current".into(),
                FolderAction::Create(CopyStart::Revision(_)) => "copy-new:commit".into(),
                FolderAction::Create(CopyStart::RemoteDefault) => "copy-new:remote".into(),
                FolderAction::Create(CopyStart::Branch(name)) => format!("copy-new:branch:{name}"),
                FolderAction::Choose(id) => format!("copy:{id}"),
                FolderAction::Cancel => "copy-cancel".into(),
                FolderAction::Retry => "copy-retry".into(),
                FolderAction::Check => "work-folder-check".into(),
                FolderAction::Close => "work-folder-close".into(),
            }
        }
        ThreadAction::New | ThreadAction::LauncherPrompt { .. } => "new-thread".to_string(),
        ThreadAction::CheckDelivery(_) => "check-delivery".into(),
        ThreadAction::ProjectConversation(id) | ThreadAction::OpenConversation { project: id, .. } => {
            format!("project-heading:{id}")
        }
        ThreadAction::NewInProject(id) => format!("list-new-thread-in:{id}"),
        ThreadAction::FocusProject(Some(id)) => format!("focus-project:{id}"),
        ThreadAction::FocusProject(None) => "all-projects".into(),
        ThreadAction::MoveProject { project, up } => format!("move-project:{project}:{up}"),
        ThreadAction::RecentProjects => "recent-projects".into(),
        ThreadAction::RemoveProject(id) => format!("remove-project:{id}"),
        ThreadAction::PreviewProjectArchive(id) => format!("archive-project:{id}"),
        ThreadAction::ConfirmProjectArchive { project, .. } => format!("confirm-project-archive:{project}"),
        ThreadAction::RestoreProject { project, .. } => format!("restore-project:{project}"),
        ThreadAction::Archived => "archived".into(),
        ThreadAction::ArchivedProject(id) => format!("archived-project:{id}"),
        ThreadAction::ArchivedThread(id) => format!("archived-thread:{id}"),
        ThreadAction::FinishThread { thread, .. } => format!("finish-thread:{thread}"),
        ThreadAction::RestoreThread(id) => format!("restore-thread:{id}"),
        ThreadAction::Goal(action) => action.control(),
        ThreadAction::Note(action) => note_control(action),
        ThreadAction::UndoOrganization => "undo-organization".into(),
        ThreadAction::DismissUndo => "dismiss-undo".into(),
        ThreadAction::UpdateProject(change) => format!("update-project:{}", change.project),
        ThreadAction::FindDestination { new_thread: true } => "new-thread-in".into(),
        ThreadAction::FindDestination { new_thread: false } => "draft-destination".into(),
        ThreadAction::SetDestination(id) => format!("destination:{}", id.as_deref().unwrap_or("none")),
        ThreadAction::LaunchIn(project) => format!("launch-in:{}", project.as_ref().map_or("none", |p| &p.id)),
        ThreadAction::RetryLaunch(_) => "retry-launch".into(),
        ThreadAction::DismissLaunch(_) => "dismiss-launch".into(),
        ThreadAction::List => "threads".into(),
        ThreadAction::Open(thread) | ThreadAction::VisitActivity(thread) => format!("thread:{thread}"),
        ThreadAction::OpenRequest(link) => thread_list::request_control(link),
        ThreadAction::OpenDecision(link) => thread_list::decision_control(link),
        ThreadAction::BackFromVisit => "request-back".into(),
        ThreadAction::BackFromList => "list-back".into(),
        ThreadAction::OpenAssignment { thread, turn } => format!("assignment:{thread}:{turn}"),
        ThreadAction::Archive => "archive".into(),
        ThreadAction::AddProject => "add-project".into(),
        ThreadAction::HiddenProjects => "hidden-projects".into(),
        ThreadAction::CloneProject => "project-source:clone".into(),
        ThreadAction::ReviewClone => "project-clone-review".into(),
        ThreadAction::ConfirmClone => "project-clone-confirm".into(),
        ThreadAction::EditClone => "project-clone-edit".into(),
        ThreadAction::CancelClone => "project-clone-cancel".into(),
        ThreadAction::OpenClone => "project-clone-open".into(),
        ThreadAction::InspectProject(id) => format!("project:{id}"),
        ThreadAction::ReviewAction { action, copy } => format!(
            "project-action:{}:{}:{}",
            action.project,
            action.script_id,
            copy.as_deref().unwrap_or_default()
        ),
        ThreadAction::ViewRun(key) => format!("action-run:{key}"),
        ThreadAction::OpenProjectFolder {
            project, index, app, ..
        } => {
            let app = match app {
                crowbar_protocol::launcher::FolderApp::Files => "files",
                crowbar_protocol::launcher::FolderApp::Terminal => "terminal",
            };
            format!("project-{app}:{project}:{index}")
        }
        ThreadAction::AskMove(_) => "move-thread".into(),
        ThreadAction::SetMoveExcerpt(_) => "move-excerpt".into(),
        ThreadAction::MoveConversation => "move-conversation".into(),
        ThreadAction::StartFresh => "start-fresh".into(),
        ThreadAction::UndoMove => "undo-move".into(),
        ThreadAction::RecoverFolder(path) => format!("recover-folder:{path}"),
        ThreadAction::RecoverDraft(DraftRecovery::Folder(_)) => "recover-draft-folder".into(),
        ThreadAction::RecoverDraft(DraftRecovery::ChooseDestination(_)) => "choose-draft-destination".into(),
        ThreadAction::BrowseRecovery { locate: true } => "locate-folder".into(),
        ThreadAction::BrowseRecovery { locate: false } => "change-folder".into(),
        ThreadAction::ConfirmRecovery => "confirm-recovery".into(),
        ThreadAction::AskChooseProject => "choose-project".into(),
        ThreadAction::ChooseProject(id) => format!("choose-project:{}", id.as_deref().unwrap_or("none")),
        ThreadAction::AskMakeProject => "make-project".into(),
        ThreadAction::CancelMakeProject => "cancel-make-project".into(),
        ThreadAction::ConfirmMakeProject => "confirm-make-project".into(),
        ThreadAction::PickProjectPlace(place) => format!("project-place:{place}"),
        ThreadAction::BrowseProjectParent => "project-parent-browse".into(),
        ThreadAction::ToggleProjectBrowse => "project-browse".into(),
        ThreadAction::BrowseProjectDir(dir) => format!("project-dir:{dir}"),
        ThreadAction::UseProjectFolder(path) => format!("project-use:{path}"),
        ThreadAction::AskDelete => "delete".into(),
        ThreadAction::Delete => "confirm-delete".into(),
        ThreadAction::AnswerClosing { thread, end: true, .. } => format!("end-windows:{thread}"),
        ThreadAction::AnswerClosing { thread, end: false, .. } => format!("keep-thread:{thread}"),
        ThreadAction::CancelDelete => "cancel-delete".into(),
        ThreadAction::Rename { .. } => "thread-menu:rename".into(),
        ThreadAction::RegenerateTitle(_) => "thread-menu:regenerate-title".into(),
        ThreadAction::MarkUnread(_) => "thread-menu:mark-unread".into(),
        ThreadAction::ArchiveThread(_) => "thread-menu:archive".into(),
        ThreadAction::AskDeleteThread(_) => "thread-menu:delete".into(),
        ThreadAction::Copy { what, .. } => match what {
            agent::CopyWhat::Path => "thread-menu:copy-path".into(),
            agent::CopyWhat::Thread => "thread-menu:copy-thread".into(),
            agent::CopyWhat::Id => "thread-menu:copy-id".into(),
        },
        ThreadAction::SignIn(None) => "sign-in".into(),
        ThreadAction::SignIn(Some(id)) => format!("sign-in:{id}"),
        ThreadAction::AskRetry(turn) | ThreadAction::RetryTurn { turn, repeat: false } => format!("retry:{turn}"),
        ThreadAction::RetryTurn { turn, repeat: true } => format!("confirm-retry:{turn}"),
        ThreadAction::RetryChoice(turn, RetryChoice::At(_)) => format!("retry-at:{turn}"),
        ThreadAction::RetryChoice(turn, _) => format!("retry-in:{turn}"),
        ThreadAction::ConfirmRetryMove(turn) => format!("confirm-retry-move:{turn}"),
        ThreadAction::CancelRetry => "cancel-retry".into(),
        ThreadAction::ContinueTurn(turn) => format!("continue-turn:{turn}"),
        ThreadAction::OpenSettings { .. } => "open-lever-settings".into(),
        ThreadAction::OpenGeneratedImage(request) => match request.target {
            crowbar_protocol::lever::GeneratedImageTarget::Viewer => format!("image-viewer:{}", request.id),
            crowbar_protocol::lever::GeneratedImageTarget::Files => format!("image-files:{}", request.id),
        },
        ThreadAction::OpenVideo(request) => format!("video:{}", request.id),
        ThreadAction::Act(id) => format!("act:{id}"),
        ThreadAction::ActWhole(id) => format!("act-whole:{id}"),
        ThreadAction::RequestWhole(id) => format!("request-whole:{id}"),
        ThreadAction::WorkBurst(key) => key.clone(),
        ThreadAction::Thought(id) => format!("thought:{id}"),
        ThreadAction::Brief(BriefPlace::Turn(turn)) => format!("brief:{turn}"),
        ThreadAction::Brief(BriefPlace::Prompt { subagent, message }) => format!("prompt:{subagent}:{message}"),
        ThreadAction::BriefWhole(BriefPlace::Turn(turn)) => format!("brief-whole:{turn}"),
        ThreadAction::BriefWhole(BriefPlace::Prompt { subagent, message }) => {
            format!("prompt-whole:{subagent}:{message}")
        }
        ThreadAction::ReadThought { turn, thought, .. } => format!("read-thought:{turn}:{thought}"),
        ThreadAction::ReadAct {
            turn,
            act,
            subagent: Some(sub),
            ..
        } => format!("read-act:{turn}:{sub}:{act}"),
        ThreadAction::ReadAct {
            turn,
            act,
            subagent: None,
            ..
        } => format!("read-act:{turn}:{act}"),
        ThreadAction::Context(turn) => format!("context:{turn}"),
        ThreadAction::ChangeView => "change-view".into(),
        ThreadAction::Changes { turn, file: None, .. } => format!("changes:{turn}"),
        ThreadAction::Changes {
            turn, file: Some(file), ..
        } => format!("change-file:{turn}:{file}"),
        ThreadAction::Subagent(id) => format!("subagent:{id}"),
        ThreadAction::OpenParentSubagent { subagent, .. } => format!("parent-subagent:{subagent}"),
        ThreadAction::CloseSubagent => "subagent-close".into(),
        ThreadAction::LoadHistory(_) => "load-history".into(),
        ThreadAction::EarlierTurns => "earlier-turns".into(),
        ThreadAction::TaskDetails(_) => "review-evidence".into(),
        ThreadAction::Guidance { thread, .. } => format!("thread-guidance:{thread}"),
        ThreadAction::AskRepeat(request) => format!("ask-repeat:{}", request.action.task().unwrap_or_default()),
        ThreadAction::CancelRepeat => "cancel-repeat".into(),
        ThreadAction::RecoverTasks(request) => {
            use crowbar_protocol::lever::RecoveryAction;
            match &request.action {
                RecoveryAction::Resume { task } => format!("resume-task:{task}"),
                RecoveryAction::ResumeRemaining {} => format!("resume-remaining:{}", request.group),
                RecoveryAction::SendAgain { task } => format!("repeat-task:{task}"),
                RecoveryAction::ReturnResults {} => format!("report-group:{}", request.group),
            }
        }
        ThreadAction::AskPromotion(_) => "ask-promotion".into(),
        ThreadAction::ConfirmPromotion(_) => "confirm-promotion".into(),
        ThreadAction::CancelPromotion => "cancel-promotion".into(),
        ThreadAction::CopyRevision(_) => "copy-revision".into(),
        ThreadAction::CheckEvidence(_) => "check-review".into(),
        ThreadAction::DraftRecheck(_) => "draft-recheck".into(),
        ThreadAction::ClearRecheck(_) => "clear-recheck".into(),
        ThreadAction::TaskSource { target, .. } => match target {
            agent::TaskPlace::Parent => "review-origin".into(),
            agent::TaskPlace::Assignment => "review-assigned".into(),
            agent::TaskPlace::Answer => "review-answer".into(),
        },
        ThreadAction::ReadAnswer { turn, .. } => format!("read-answer:{turn}"),
        ThreadAction::Waits => "waits".into(),
        ThreadAction::ToggleLiveFooter(turn) => format!("working-footer:{turn}"),
        ThreadAction::ToggleSubagentFooter(id) => format!("working-footer:{id}"),
        ThreadAction::StopWaitingChild(thread) => format!("stop-wait-child:{thread}"),
        ThreadAction::StopWaitingTurn => "stop-wait-turn".into(),
        ThreadAction::StopRunning(id) => format!("stop-running:{id}"),
        ThreadAction::HeaderMenu => "thread-more".into(),
        ThreadAction::Unqueue(id) => format!("unqueue:{id}"),
        ThreadAction::EndWait(id) => format!("end-wait:{id}"),
        ThreadAction::ToggleShareMenu => "share-clipboard".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Once) => "share-clipboard-once".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance) => "share-clipboard-allowance".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Off) | ThreadAction::ClearClipboardShare => {
            "share-clipboard-off".into()
        }
        ThreadAction::ClearDesktopSoundShare => "share-sound-off".into(),
        ThreadAction::ToggleVisualShareMenu => "share-window".into(),
        ThreadAction::SelectVisualTarget(VisualShareTarget::Window(id)) => format!("share-target:window:{id}"),
        ThreadAction::SelectVisualTarget(VisualShareTarget::Display(name)) => format!("share-target:display:{name}"),
        ThreadAction::PickVisualShare {
            scope: ShareScope::Once,
            ..
        } => "share-window-once".into(),
        ThreadAction::PickVisualShare {
            scope: ShareScope::Allowance,
            ..
        } => "share-window-allowance".into(),
        ThreadAction::ClearVisualShare => "share-window-off".into(),
        ThreadAction::RevokeVisualAllowance(VisualShareTarget::Window(id)) => {
            format!("share-revoke:window:{id}")
        }
        ThreadAction::RevokeVisualAllowance(VisualShareTarget::Display(name)) => {
            format!("share-revoke:display:{name}")
        }
        ThreadAction::ToggleUseShareMenu => "share-use".into(),
        ThreadAction::PickUseShare {
            scope: ShareScope::Once,
            ..
        } => "share-use-once".into(),
        ThreadAction::PickUseShare {
            scope: ShareScope::Allowance,
            ..
        } => "share-use-allowance".into(),
        ThreadAction::ClearUseShare => "share-use-off".into(),
        ThreadAction::RevokeUseShare(VisualShareTarget::Window(id)) => {
            format!("share-use-revoke:window:{id}")
        }
        ThreadAction::RevokeUseShare(VisualShareTarget::Display(name)) => {
            format!("share-use-revoke:display:{name}")
        }
        ThreadAction::OpenDraft(id) => id.clone(),
        ThreadAction::DiscardDraft(id) => format!("discard-{id}"),
    }
}

fn note_control(action: &NoteAction) -> String {
    match action {
        NoteAction::Open(project) => format!("project-notes:{project}"),
        NoteAction::KeepText { .. } | NoteAction::KeepMessage { .. } => "keep-as-note".into(),
        NoteAction::Write => "note-new".into(),
        NoteAction::Resume => "note-resume".into(),
        NoteAction::Edit(id) => format!("note-edit:{id}"),
        NoteAction::Forget(id) => format!("note-forget:{id}"),
        NoteAction::Select(id) => format!("note:{id}"),
        NoteAction::Save => "note-save".into(),
        NoteAction::Cancel => "note-cancel".into(),
        NoteAction::Undo => "note-undo".into(),
        NoteAction::Filter(kind) => format!("note-filter:{}", kind.map_or("all", NoteKind::as_str)),
        NoteAction::Typed(_)
        | NoteAction::Revise(..)
        | NoteAction::Search(_)
        | NoteAction::Step { .. }
        | NoteAction::Unopened(_) => "notes".into(),
    }
}

/// A button for an act that cannot be undone: the danger colour, not filled,
/// so it never reads as the way forward.
pub(crate) fn danger_colors(p: Palette) -> ButtonColors {
    ButtonColors {
        bg: None,
        border: Some(p.danger()),
        text: p.danger(),
        focus_bg: Some(style::mix(p.canvas, p.danger(), 0.14)),
        focus_border: p.text,
        hover_bg: Some(style::mix(p.canvas, p.danger(), 0.14)),
        hover_opacity: None,
    }
}

pub(super) fn recovery_colors(p: Palette) -> ButtonColors {
    let fill = crowbar_theme::color::selection_background(style::block_fill(p), p.inks.selection);
    ButtonColors {
        text: crowbar_theme::ensure_contrast(style::accent_ink(p), fill, 4.5),
        focus_border: crowbar_theme::ensure_contrast(p.focus, fill, 3.),
        focus_bg: Some(fill),
        hover_bg: Some(fill),
        ..button_colors(p, false)
    }
}

pub(super) fn button_frame(
    id: ElementId,
    label: SharedString,
    enabled: bool,
    colors: ButtonColors,
    strong: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_disabled(!enabled)
        .relative()
        .when(enabled, |d| d.tab_index(0).cursor_pointer())
        .min_h(p.grow(style::CONTROL))
        .px(px(12.))
        .py(px(3.))
        .flex()
        .items_center()
        .rounded(px(style::RADIUS_S))
        .border_1()
        .border_color(colors.border.map_or_else(transparent_black, |color| rgb(color).into()))
        .text_size(p.interface.px(style::UI))
        .text_color(rgb(colors.text))
        .when_some(colors.bg, |s, bg| s.bg(rgb(bg)))
        .font_weight(if strong {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .focus(move |s| {
            let s = s.border_dashed().border_color(rgb(colors.focus_border));
            if let Some(bg) = colors.focus_bg {
                s.bg(rgb(bg))
            } else {
                s
            }
        })
        .when(!enabled, |s| s.opacity(0.5))
}

pub(super) struct ButtonSpec {
    pub(super) id: ElementId,
    pub(super) label: SharedString,
    pub(super) action: ThreadAction,
    pub(super) enabled: bool,
    pub(super) colors: ButtonColors,
    pub(super) strong: bool,
}

pub(super) struct FolderRowSpec {
    pub(super) id: SharedString,
    pub(super) name: String,
    pub(super) note: Option<&'static str>,
    pub(super) action: ThreadAction,
    pub(super) on: bool,
}

pub(super) struct ToggleSpec {
    pub(super) label: String,
    pub(super) open: bool,
    pub(super) action: ThreadAction,
    pub(super) color: u32,
    pub(super) stretch: bool,
    pub(super) focus_composer: bool,
}

#[derive(Clone, Copy)]
pub(super) enum ThreadFade {
    Top,
    Newest,
}

impl ThreadFade {
    fn clip(self, bounds: Bounds<Pixels>, stop: f32, tiles: &mut [(u64, Bounds<Pixels>)]) {
        let line = bounds.top() + bounds.size.height * stop;
        for (_, tile) in tiles {
            if !tile.intersects(&bounds) {
                continue;
            }
            let visible = match self {
                ThreadFade::Top => Bounds::from_corners(point(tile.left(), line), tile.bottom_right()),
                ThreadFade::Newest => Bounds::from_corners(tile.origin, point(tile.right(), line)),
            };
            *tile = tile.intersect(&visible);
        }
    }
}

impl AgentSurface {
    pub(super) fn thread_fade(&self, p: Palette, edge: ThreadFade) -> Div {
        let clear = rgba(p.canvas << 8);
        let solid = rgb(p.canvas);
        let fade = div().absolute().left_0().w_full();
        let (fade, stop, background) = match edge {
            ThreadFade::Top => {
                let stop = 0.46;
                (
                    fade.debug_selector(|| "drawer-top-fade".to_owned()).top_0().h(px(14.)),
                    stop,
                    linear_gradient(180., linear_color_stop(solid, stop), linear_color_stop(clear, 1.)),
                )
            }
            ThreadFade::Newest => {
                let stop = 0.35;
                (
                    fade.bottom_0().h(px(NEWEST_HEIGHT)),
                    stop,
                    linear_gradient(180., linear_color_stop(clear, 0.), linear_color_stop(solid, stop)),
                )
            }
        };
        fade.bg(background)
            .when(!self.workspace_previews().active().is_empty(), |fade| {
                let frame = self.frame.clone();
                fade.child(
                    canvas(
                        move |bounds, _, _| {
                            edge.clip(bounds, stop, &mut frame.borrow_mut().preview_tiles);
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
    }

    pub(super) fn control(&self, id: String, in_thread: bool) -> impl IntoElement {
        tracked(&self.frame, id, in_thread)
    }

    pub(super) fn subagent_area_tracker(&self) -> impl IntoElement {
        let frame = self.frame.clone();
        canvas(
            move |bounds, _, _| frame.borrow_mut().subagent_area = Some(bounds),
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub(super) fn control_anchor(&self, id: &str) -> Option<Point<Pixels>> {
        self.frame
            .borrow()
            .controls
            .iter()
            .find(|(name, _, _)| name == id)
            .map(|(_, bounds, _)| bounds.bottom_left())
    }

    pub(super) fn thread_control(&self, id: String) -> impl IntoElement {
        self.control(id, true)
    }

    pub(super) fn workspace_control(&self, id: String, focus: FocusHandle) -> impl IntoElement {
        self.frame.borrow_mut().workspace_controls.push(focus);
        self.thread_control(id)
    }

    pub(super) fn track_workspace_preview(&self, number: u64) -> impl IntoElement {
        let frame = self.frame.clone();
        canvas(
            move |bounds, window, _| {
                let screen = Bounds {
                    origin: point(px(0.), px(0.)),
                    size: window.viewport_size(),
                };
                let area = bounds.intersect(&window.content_mask().bounds).intersect(&screen);
                frame.borrow_mut().preview_tiles.push((number, area));
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn visible_control(&self, id: String) -> impl IntoElement {
        visible_in(self.frame.clone(), id)
    }

    /// What a button drawn by the shared quote card holds to be among the
    /// drawer's visible controls.
    pub(super) fn control_mark(&self) -> crate::quote_card::Mark {
        let frame = self.frame.clone();
        Rc::new(move |id: SharedString| visible_in(frame.clone(), id.to_string()).into_any_element())
    }

    pub(super) fn start_actions(
        &self,
        controller: &AgentRenderSnapshot,
        short: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Div) {
        use crowbar_ui::Icon;
        let state = &controller.state;
        let row = |id: &'static str, glyph: Svg, label: &'static str, live: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .relative()
                .flex_none()
                .min_h(p.grow(if short { 24. } else { 32. }))
                .px(px(8.))
                .border_1()
                .border_color(transparent_black())
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(p.interface.px(style::UI))
                .text_color(rgb(if live { p.text } else { p.muted }))
                .when(live, |d| {
                    d.focus(style::button_focus(p))
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                })
                .child(glyph.flex_none())
                .child(div().flex_1().min_w_0().child(label))
                .child(self.thread_control(id.to_string()))
        };
        let shortcut = |id,
                        glyph,
                        label: &'static str,
                        key: &'static str,
                        live: bool,
                        activate: fn(&mut Self, &mut Window, &mut Context<Self>),
                        cx: &mut Context<Self>| {
            row(id, p.icon(glyph, p.muted, 14.), label, live)
                .role(Role::Button)
                .aria_label(label)
                .aria_disabled(!live)
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .rounded(px(4.))
                        .bg(rgb(style::block_fill(p)))
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(key),
                )
                .when(live, |b| {
                    b.tab_index(0)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, w, cx| activate(this, w, cx)))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                && event.keystroke.modifiers == Modifiers::default()
                            {
                                cx.stop_propagation();
                                if !event.is_held {
                                    activate(this, w, cx);
                                }
                            }
                        }))
                })
        };
        let blank = controller.draft.is_empty();
        let commands = shortcut(
            "empty-commands",
            Icon::Terminal,
            "Browse commands",
            "/",
            blank,
            |this, w, cx| {
                if this.input.read(cx).text().is_empty() {
                    this.dispatch_intent(AgentIntent::BrowseCommands, w, cx);
                }
            },
            cx,
        )
        .when(!blank, |b| {
            b.tooltip(move |_, cx| {
                cx.new(|_| style::Tip::new("Commands start in a blank message", p))
                    .into()
            })
        });
        let model = shortcut(
            "empty-model",
            Icon::List,
            "Choose a model",
            "/model",
            true,
            Self::toggle_picker,
            cx,
        );
        let mode = shortcut(
            "empty-mode",
            Icon::Lock,
            "Choose a permission mode",
            "/mode",
            true,
            Self::toggle_mode_picker,
            cx,
        )
        .tooltip(move |_, cx| {
            cx.new(|_| style::Tip::new("Choose when the Agent asks permission", p))
                .into()
        });
        let group = || div().flex().flex_col().gap(px(if short { 2. } else { 4. }));
        let commands = group()
            .child(commands.when(blank, |b| self.reveal_thread_button(b, window, cx)))
            .child(self.reveal_thread_button(model, window, cx))
            .child(self.reveal_thread_button(mode, window, cx));
        let mut share = |id, name, label, menu, cx: &mut Context<Self>| {
            let live = state.can_share();
            let button = row(id, icon(name, p.muted, 14.), label, live)
                .child(disclosure_icon(controller.share_menu == Some(menu), p.muted));
            Self::share_trigger(button, label, menu, controller.share_menu, live, cx)
                .when(live, |b| self.reveal_thread_button(b, window, cx))
        };
        let sharing = group()
            .child(share(
                "empty-hint-clipboard",
                "clipboard",
                "Share clipboard",
                ShareMenuKind::Clipboard,
                cx,
            ))
            .child(share(
                "empty-hint-window",
                "display",
                "Share a window or display",
                ShareMenuKind::Visual,
                cx,
            ));
        (commands, sharing)
    }

    pub(super) fn newest_button(
        &self,
        live: bool,
        composing: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = if live { "Jump to live reply" } else { "Jump to latest" };
        let ink = if live { p.focus } else { p.text };
        div()
            .id("agent-newest")
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .block_mouse_except_scroll()
            .relative()
            .h(p.grow(style::CONTROL))
            .pl(px(8.))
            .pr(px(12.))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .focus(style::button_focus(p))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .shadow_md()
            .cursor_pointer()
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(ink))
            .child(icon("chevron-down", ink, 14.))
            .child(label)
            .child(tracked(&self.frame, "newest".into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| activate_button(button, move |this, w, cx| this.jump_to_latest(composing, w, cx), cx))
    }

    pub(super) fn composer_link(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: impl Into<SharedString>,
        action: ThreadAction,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = label.into();
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .relative()
            .tab_index(0)
            .h(p.grow(24.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(6.))
            .gap(px(4.))
            .border_1()
            .border_color(transparent_black())
            .rounded(px(style::RADIUS_S))
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .child(div().flex_none().child(icon(glyph, p.muted, 12.)))
            .child(div().min_w_0().text_ellipsis().child(label))
            .child(tracked(&self.frame, id.into(), false))
            .map(|button| {
                activate_button(
                    button,
                    move |this, w, cx| {
                        this.focus_composer(w, cx);
                        this.action(action.clone(), w, cx);
                    },
                    cx,
                )
            })
    }

    pub(super) fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_with(
            ButtonSpec {
                id: id.into(),
                label: label.into(),
                action,
                enabled,
                colors: button_colors(p, false),
                strong: false,
            },
            p,
            cx,
        )
    }

    pub(super) fn recovery_button(&self, recovery: DraftRecovery, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, label) = match &recovery {
            DraftRecovery::Folder(request) => {
                let key = gpui::hash(&(&request.project, &request.path, &request.identity.0, &request.shared));
                (("recover-draft-folder", key), "Recover folder")
            }
            DraftRecovery::ChooseDestination(project) => {
                (("choose-draft-destination", gpui::hash(project)), "Choose destination")
            }
        };
        let colors = recovery_colors(p);
        self.button_with(
            ButtonSpec {
                id: id.into(),
                label: label.into(),
                action: ThreadAction::RecoverDraft(recovery),
                enabled: true,
                colors,
                strong: true,
            },
            p,
            cx,
        )
        .ml(px(-8.))
        .px(px(8.))
        .gap(px(4.))
        .child(disclosure_icon(false, colors.text))
    }

    pub(super) fn primary_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_with(
            ButtonSpec {
                id: id.into(),
                label: label.into(),
                action,
                enabled,
                colors: button_colors(p, true),
                strong: true,
            },
            p,
            cx,
        )
    }

    pub(super) fn danger_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_with(
            ButtonSpec {
                id: id.into(),
                label: label.into(),
                action,
                enabled,
                colors: danger_colors(p),
                strong: true,
            },
            p,
            cx,
        )
    }

    pub(super) fn button_with(&self, spec: ButtonSpec, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let ButtonSpec {
            id,
            label,
            action,
            enabled,
            colors,
            strong,
        } = spec;
        let control = control_id(&action);
        let in_thread = !matches!(&action, ThreadAction::WorkFolder(choice)
            if !matches!(choice, crate::agent::controller::FolderAction::ShowFork | crate::agent::controller::FolderAction::Compare { .. }))
            && !matches!(
                action,
                ThreadAction::FocusProject(_)
                    | ThreadAction::CheckDelivery(_)
                    | ThreadAction::RetryLaunch(_)
                    | ThreadAction::DismissLaunch(_)
                    | ThreadAction::AddProject
                    | ThreadAction::HiddenProjects
                    | ThreadAction::UndoOrganization
                    | ThreadAction::DismissUndo
                    | ThreadAction::AnswerClosing { .. }
                    | ThreadAction::ChangeView
                    | ThreadAction::CloneProject
                    | ThreadAction::ReviewClone
                    | ThreadAction::ConfirmClone
                    | ThreadAction::EditClone
                    | ThreadAction::CancelClone
                    | ThreadAction::OpenClone
                    | ThreadAction::FindDestination { .. }
                    | ThreadAction::Goal(_)
                    | ThreadAction::InspectProject(_)
                    | ThreadAction::ViewRun(_)
                    | ThreadAction::RecoverDraft(_)
                    | ThreadAction::AskMove(_)
                    | ThreadAction::AskChooseProject
                    | ThreadAction::ConfirmMakeProject
                    | ThreadAction::BrowseProjectParent
            )
            && !matches!(
                action,
                ThreadAction::Changes {file: None, ..} | ThreadAction::EarlierTurns if self.showing_changes()
            );
        button_frame(id, label.clone(), enabled, colors, strong, p)
            .when(enabled, |s| {
                s.hover(move |s| {
                    let s = if let Some(bg) = colors.hover_bg {
                        s.bg(rgb(bg))
                    } else {
                        s
                    };
                    if let Some(op) = colors.hover_opacity {
                        s.opacity(op)
                    } else {
                        s
                    }
                })
            })
            .when(!label.is_empty(), |button| button.child(label))
            .map(|button| match &action {
                ThreadAction::LoadHistory(_) => button.child(self.visible_control(control)),
                _ => button.child(self.control(control, in_thread)),
            })
            .when(enabled, |button| {
                activate_button(button, move |this, w, cx| this.action(action.clone(), w, cx), cx)
            })
    }

    pub(super) fn folder_row(&self, spec: FolderRowSpec, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let FolderRowSpec {
            id,
            name,
            note,
            action,
            on,
        } = spec;
        let click = action.clone();
        let control = control_id(&action);
        let fill = p.surface;
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(note.map_or_else(|| name.clone(), |note| format!("{name}, {note}")))
            .when(on, StatefulInteractiveElement::aria_active_descendant)
            .relative()
            .flex_none()
            .w_full()
            .min_h(p.grow(style::CONTROL))
            .py(px(4.))
            .px(px(8.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .when(on, |r| {
                r.bg(rgb(fill)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(rgb(p.focus)),
                )
            })
            .focus(style::button_focus(p))
            .hover(move |s| s.bg(rgb(fill)))
            .child(icon("folder", p.muted, 14.))
            .child(
                div()
                    .min_w_0()
                    .line_height(p.mono.line(18.))
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::SMALL))
                    .text_color(rgb(p.text))
                    .child(style::middle_ellipsis(&name, 108)),
            )
            .when_some(note, |row, note| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(note),
                )
            })
            .child(self.visible_control(control))
            .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(action.clone(), w, cx);
            }))
    }

    pub(super) fn toggle(&self, spec: ToggleSpec, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        self.toggle_sized(spec, p, cx)
    }

    pub(super) fn whole_toggle(
        &self,
        (whole, action, focus_composer): (bool, ThreadAction, bool),
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let toggle = self.toggle(
            ToggleSpec {
                label: if whole { "All of it" } else { "Show all of it" }.into(),
                open: whole,
                action,
                color: p.muted,
                stretch: false,
                focus_composer,
            },
            p,
            cx,
        );
        reveal_on_focus(toggle, &[scroll], window, cx)
    }

    pub(super) fn compact_toggle(
        &self,
        label: String,
        open: bool,
        action: ThreadAction,
        color: u32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let control = control_id(&action);
        div()
            .id(SharedString::from(control.clone()))
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(open)
            .tab_index(0)
            .relative()
            .max_w_full()
            .min_w_0()
            .min_h(p.grow(24.))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(style::hover_fill(p)))
            .text_size(p.interface.px(style::META))
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(disclosure_icon(open, color))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().child(label))
            .child(self.thread_control(control))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| activate_button(button, move |this, w, cx| this.action(action.clone(), w, cx), cx))
    }

    fn toggle_sized(&self, spec: ToggleSpec, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let ToggleSpec {
            label,
            open,
            action,
            color,
            stretch,
            focus_composer,
        } = spec;
        let control = control_id(&action);
        let aria = label.clone();
        let text = if stretch {
            div().flex_1().min_w_0().text_ellipsis().child(label)
        } else {
            div().flex_none().child(label)
        };
        div()
            .id(SharedString::from(control.clone()))
            .role(Role::Button)
            .aria_label(aria)
            .aria_expanded(open)
            .relative()
            .tab_index(0)
            .when(!stretch, gpui::Styled::flex_none)
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(4.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(disclosure_icon(open, color))
            .child(text)
            .child(self.thread_control(control))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| {
                activate_with_source(
                    button,
                    move |this, keyboard, w, cx| {
                        this.action(action.clone(), w, cx);
                        if focus_composer && !keyboard {
                            this.focus_composer(w, cx);
                        }
                    },
                    cx,
                )
            })
    }

    pub(super) fn live_tail_box(
        &self,
        state: &agent::AgentState,
        ids: (&str, &str),
        log_size: Size<Pixels>,
        text: String,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        use std::hash::{Hash as _, Hasher as _};
        let (key, scope) = ids;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        log_size.hash(&mut hasher);
        text.hash(&mut hasher);
        let fingerprint = hasher.finish();
        let tails = self.live_tails().clone();
        let (handle, pinned) = {
            let mut map = tails.borrow_mut();
            let entry = map.entry(key.to_string()).or_default();
            let max_y: f32 = entry.handle.max_offset().y.into();
            let prev_max_y = entry.last_max_y;
            let grew_height = prev_max_y > 0.0 && max_y > prev_max_y + 1.0;
            if entry.mounted && max_y > 0.0 && !grew_height {
                entry.pinned = super::super::reading::update_tail_pin(entry.handle.offset().y.into(), max_y);
            }
            entry.last_max_y = max_y;
            let changed = !entry.mounted || fingerprint != entry.last_fingerprint || grew_height;
            entry.mounted = true;
            entry.last_fingerprint = fingerprint;
            if entry.pinned && changed {
                entry.handle.scroll_to_bottom();
            }
            (entry.handle.clone(), entry.pinned)
        };
        let scroll_handle = handle.clone();
        let tails_scroll = tails.clone();
        let key_scroll = key.to_string();
        let sel = self.selection_render_ctx(state, &handle, p, cx);
        let log = div()
            .id(SharedString::from(format!("tail-scroll:{key}")))
            .w_full()
            .max_h(log_size.height)
            .overflow_y_scroll()
            .role(Role::Log)
            .aria_label("Command details")
            .aria_value(text.clone())
            .px(px(8.))
            .bg(rgb(style::block_fill(p)))
            .font(literal_font(p.mono))
            .text_size(p.mono.px(style::META))
            .line_height(p.mono.line(LOG_LINE))
            .text_color(rgb(p.muted))
            .on_scroll(cx.listener(move |_, _, _, cx| {
                let offset_y: f32 = scroll_handle.offset().y.into();
                let max_y: f32 = scroll_handle.max_offset().y.into();
                let now_pinned = super::super::reading::update_tail_pin(offset_y, max_y);
                if let Some(entry) = tails_scroll.borrow_mut().get_mut(&key_scroll)
                    && entry.pinned != now_pinned
                {
                    entry.pinned = now_pinned;
                    cx.notify();
                }
            }))
            .child(sel.selectable_plain(scope, text, ""));
        let mut box_col = div().w_full().flex().flex_col().gap(px(4.)).child(
            div()
                .w_full()
                .py(px(LOG_INSET))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(style::block_fill(p)))
                .child(scroll_panel(log, handle.clone(), p.mono.line(LOG_LINE), p, None)),
        );
        if !pinned {
            let control = format!("tail-live:{key}");
            let tails_jump = tails.clone();
            let key_jump = key.to_string();
            let handle_jump = handle.clone();
            let jump = move |cx: &mut Context<Self>| {
                if let Some(entry) = tails_jump.borrow_mut().get_mut(&key_jump) {
                    entry.pinned = true;
                }
                let max_y = handle_jump.max_offset().y;
                handle_jump.set_offset(point(px(0.), -max_y));
                handle_jump.scroll_to_bottom();
                cx.notify();
            };
            let jump_click = jump.clone();
            box_col = box_col.child(
                div().w_full().flex().justify_end().child(
                    div()
                        .id(SharedString::from(control.clone()))
                        .role(Role::Button)
                        .aria_label("Jump to live output")
                        .relative()
                        .tab_index(0)
                        .h(p.grow(22.))
                        .px(px(8.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .focus(style::button_focus(p))
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.muted))
                        .child(icon("chevron-down", p.muted, 11.))
                        .child("Jump to live")
                        .child(tracked(&self.frame, control, true))
                        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            jump_click(cx);
                            this.focus_composer(w, cx);
                        }))
                        .on_action(cx.listener(move |_, _: &SendMessage, _, cx| {
                            cx.stop_propagation();
                            jump(cx);
                        })),
                ),
            );
        }
        box_col
    }
}

fn visible_in(frame: Rc<std::cell::RefCell<ControlFrame>>, id: String) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if window.content_mask().bounds.contains(&bounds.center()) {
                frame.borrow_mut().controls.push((id, bounds, false));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}
