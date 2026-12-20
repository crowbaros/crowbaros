// SPDX-License-Identifier: MIT
use super::*;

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
            focus_border: p.text,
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
        ThreadAction::ForkFolder(action) => {
            use crate::agent::controller::FolderAction;
            match action {
                FolderAction::Show => "fork-copies".into(),
                FolderAction::Create => "fork-copy-new".into(),
                FolderAction::Original => "fork-copy-original".into(),
                FolderAction::More => "fork-copy-more".into(),
                FolderAction::Close => "fork-copy-close".into(),
                FolderAction::Choose(id) => format!("fork-copy:{id}"),
            }
        }
        ThreadAction::New | ThreadAction::LauncherPrompt { .. } => "new-thread".to_string(),
        ThreadAction::NewInProject(id) => format!("list-new-thread-in:{id}"),
        ThreadAction::FocusProject(Some(id)) => format!("focus-project:{id}"),
        ThreadAction::FocusProject(None) => "all-projects".into(),
        ThreadAction::MoveProject { project, up } => format!("move-project:{project}:{up}"),
        ThreadAction::RecentProjects => "recent-projects".into(),
        ThreadAction::UpdateProject(change) => format!("update-project:{}", change.project),
        ThreadAction::FindDestination { new_thread: true } => "new-thread-in".into(),
        ThreadAction::FindDestination { new_thread: false } => "draft-destination".into(),
        ThreadAction::SetDestination(id) => format!("destination:{}", id.as_deref().unwrap_or("none")),
        ThreadAction::List => "threads".into(),
        ThreadAction::Open(thread) => format!("thread:{thread}"),
        ThreadAction::OpenRequest(link) => thread_list::request_control(link),
        ThreadAction::BackFromRequest => "request-back".into(),
        ThreadAction::OpenAssignment { thread, turn } => format!("assignment:{thread}:{turn}"),
        ThreadAction::Archive => "archive".into(),
        ThreadAction::AddProject => "add-project".into(),
        ThreadAction::CloneProject => "project-source:clone".into(),
        ThreadAction::ReviewClone => "project-clone-review".into(),
        ThreadAction::ConfirmClone => "project-clone-confirm".into(),
        ThreadAction::EditClone => "project-clone-edit".into(),
        ThreadAction::CancelClone => "project-clone-cancel".into(),
        ThreadAction::OpenClone => "project-clone-open".into(),
        ThreadAction::InspectProject(id) => format!("project:{id}"),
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
        ThreadAction::BrowseRecovery { locate: true } => "locate-folder".into(),
        ThreadAction::BrowseRecovery { locate: false } => "change-folder".into(),
        ThreadAction::ConfirmRecovery => "confirm-recovery".into(),
        ThreadAction::AskChooseProject => "choose-project".into(),
        ThreadAction::ChooseProject(id) => format!("choose-project:{}", id.as_deref().unwrap_or("none")),
        ThreadAction::AskMakeProject => "make-project".into(),
        ThreadAction::CancelMakeProject => "cancel-make-project".into(),
        ThreadAction::ConfirmMakeProject => "confirm-make-project".into(),
        ThreadAction::PickProjectPlace(place) => format!("project-place:{place}"),
        ThreadAction::ToggleProjectBrowse => "project-browse".into(),
        ThreadAction::BrowseProjectDir(dir) => format!("project-dir:{dir}"),
        ThreadAction::UseProjectFolder(path) => format!("project-use:{path}"),
        ThreadAction::AskDelete => "delete".into(),
        ThreadAction::Delete => "confirm-delete".into(),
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
        ThreadAction::SignIn => "sign-in".into(),
        ThreadAction::OpenSettings { .. } => "open-lever-settings".into(),
        ThreadAction::OpenGeneratedImage(request) => match request.target {
            crowbar_protocol::lever::GeneratedImageTarget::Viewer => format!("image-viewer:{}", request.id),
            crowbar_protocol::lever::GeneratedImageTarget::Files => format!("image-files:{}", request.id),
        },
        ThreadAction::Act(id) => format!("act:{id}"),
        ThreadAction::ActWhole(id) => format!("act-whole:{id}"),
        ThreadAction::WorkBurst(key) => key.clone(),
        ThreadAction::Thought(id) => format!("thought:{id}"),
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
        ThreadAction::EarlierTurns => "earlier-turns".into(),
        ThreadAction::ReviewDetails(_) => "review-evidence".into(),
        ThreadAction::AskPromotion(_) => "ask-promotion".into(),
        ThreadAction::ConfirmPromotion(_) => "confirm-promotion".into(),
        ThreadAction::CancelPromotion => "cancel-promotion".into(),
        ThreadAction::CopyRevision(_) => "copy-revision".into(),
        ThreadAction::CheckReview(_) => "check-review".into(),
        ThreadAction::DraftRecheck(_) => "draft-recheck".into(),
        ThreadAction::ClearRecheck(_) => "clear-recheck".into(),
        ThreadAction::ReviewSource { target, .. } => match target {
            agent::ReviewTarget::Parent => "review-origin".into(),
            agent::ReviewTarget::Assignment => "review-assigned".into(),
            agent::ReviewTarget::Answer => "review-answer".into(),
        },
        ThreadAction::ReadAnswer { turn, .. } => format!("read-answer:{turn}"),
        ThreadAction::Waits => "waits".into(),
        ThreadAction::ToggleLiveFooter(turn) => format!("working-footer:{turn}"),
        ThreadAction::StopWaitingChild(thread) => format!("stop-wait-child:{thread}"),
        ThreadAction::StopWaitingTurn => "stop-wait-turn".into(),
        ThreadAction::HeaderMenu => "thread-more".into(),
        ThreadAction::Unqueue(id) => format!("unqueue:{id}"),
        ThreadAction::EndWait(id) => format!("end-wait:{id}"),
        ThreadAction::ToggleShareMenu => "share-clipboard".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Once) => "share-clipboard-once".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance) => "share-clipboard-allowance".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Off) | ThreadAction::ClearClipboardShare => {
            "share-clipboard-off".into()
        }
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

impl AgentSurface {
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

    pub(super) fn project_row_control(&self, id: String) -> impl IntoElement {
        let frame = self.frame.clone();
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
            cx,
        )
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
            cx,
        )
    }

    pub(super) fn button_with(&self, spec: ButtonSpec, cx: &mut Context<Self>) -> Stateful<Div> {
        let ButtonSpec {
            id,
            label,
            action,
            enabled,
            colors,
            strong,
        } = spec;
        let click = action.clone();
        let control = control_id(&action);
        let in_thread = !matches!(&action, ThreadAction::ForkFolder(choice)
            if *choice != crate::agent::controller::FolderAction::Show)
            && !matches!(
                action,
                ThreadAction::FocusProject(_)
                    | ThreadAction::AddProject
                    | ThreadAction::ChangeView
                    | ThreadAction::CloneProject
                    | ThreadAction::ReviewClone
                    | ThreadAction::ConfirmClone
                    | ThreadAction::EditClone
                    | ThreadAction::CancelClone
                    | ThreadAction::OpenClone
                    | ThreadAction::FindDestination { .. }
                    | ThreadAction::InspectProject(_)
                    | ThreadAction::AskMove(_)
                    | ThreadAction::AskChooseProject
                    | ThreadAction::ConfirmMakeProject
            )
            && !matches!(
                action,
                ThreadAction::Changes {file: None, ..} | ThreadAction::EarlierTurns if self.showing_changes()
            );
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_disabled(!enabled)
            .relative()
            .when(enabled, |d| d.tab_index(0))
            .min_h(px(style::CONTROL))
            .px(px(12.))
            .py(px(3.))
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(colors.border.map_or_else(transparent_black, |color| rgb(color).into()))
            .text_size(px(style::UI))
            .text_color(rgb(colors.text))
            .when_some(colors.bg, |s, bg| s.bg(rgb(bg)))
            .font_weight(if strong {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .focus(move |s| {
                let s = s.border_color(rgb(colors.focus_border));
                if let Some(bg) = colors.focus_bg {
                    s.bg(rgb(bg))
                } else {
                    s
                }
            })
            .when(!enabled, |s| s.opacity(0.5))
            .when(enabled, |s| {
                s.cursor_pointer().hover(move |s| {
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
            .child(label)
            .child(self.control(control, in_thread))
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.action(click.clone(), w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled {
                    this.action(action.clone(), w, cx);
                }
            }))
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
            .min_h(px(style::CONTROL))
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
            .focus(move |s| s.border_color(rgb(p.focus)))
            .hover(move |s| s.bg(rgb(fill)))
            .child(icon("folder", p.muted, 14.))
            .child(
                div()
                    .min_w_0()
                    .line_height(px(18.))
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.text))
                    .child(style::middle_ellipsis(&name, 108)),
            )
            .when_some(note, |row, note| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(note),
                )
            })
            .child(self.project_row_control(control))
            .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(action.clone(), w, cx);
            }))
    }

    pub(super) fn toggle(&self, spec: ToggleSpec, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        self.toggle_sized(spec, p, cx)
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
            .relative()
            .max_w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(style::hover_fill(p)))
            .text_size(px(style::META))
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(disclosure_icon(open, color))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().child(label))
            .child(self.thread_control(control))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.action(action.clone(), w, cx);
            }))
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
        let key_action = action.clone();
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
            .focus(move |s| s.border_color(rgb(p.focus)))
            .text_size(px(style::SMALL))
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(disclosure_icon(open, color))
            .child(text)
            .child(self.thread_control(control))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, _, w, cx| {
                this.action(action.clone(), w, cx);
                if focus_composer {
                    this.focus_composer(w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(key_action.clone(), w, cx);
            }))
    }

    pub(super) fn live_tail_box(
        &self,
        state: &agent::AgentState,
        key: &str,
        scope: &str,
        text: String,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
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
        let mut box_col = div().w_full().flex().flex_col().gap(px(4.)).child(
            div()
                .id(SharedString::from(format!("tail-scroll:{key}")))
                .w_full()
                .max_h(px(180.))
                .overflow_y_scroll()
                .track_scroll(&handle)
                .px(px(8.))
                .py(px(6.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(style::block_fill(p)))
                .font_family("IBM Plex Mono")
                .text_size(px(style::META))
                .line_height(px(17.))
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
                .child(sel.selectable_plain(scope, text, "")),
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
                        .h(px(22.))
                        .px(px(8.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .text_size(px(style::META))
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
