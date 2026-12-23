// SPDX-License-Identifier: MIT
use super::controls::control_id;
use super::picker::{SettingsLine, settings_line};
use super::turn::field_fill;
use super::*;
use crate::compositor::ShareKind;
use crowbar_protocol::lever::{
    SHARE_KIND_DISPLAY, SHARE_KIND_RECORD_DISPLAY, SHARE_KIND_RECORD_SOUND, SHARE_KIND_RECORD_WINDOW,
    SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW, normalize_window_id,
};

/// Picks the initial highlighted row when opening the Window/Display Share
/// popover:
/// 1. First pending `Requested` target not yet allowed,
/// 2. `controller.visual_picker_target` (the active window behind the drawer,
///    or last selected target),
/// 3. First unshared capturable target,
/// 4. Row `0`.
pub(crate) fn initial_visual_share_row(controller: &AgentRenderSnapshot, targets: &[VisualShareTarget]) -> usize {
    let use_mode = controller.share_menu == Some(ShareMenuKind::Use);
    let allowances = if use_mode {
        &controller.use_allowances
    } else {
        &controller.visual_allowances
    };
    let requested = AgentSurface::waiting_visual_request_targets(controller, use_mode);
    let matches_requested = |t: &VisualShareTarget| match t {
        VisualShareTarget::Window(id) => requested.contains(&VisualShareTarget::Window(normalize_window_id(id))),
        other @ VisualShareTarget::Display(_) => requested.contains(other),
    };
    targets
        .iter()
        .position(|t| matches_requested(t) && !allowances.contains(t))
        .or_else(|| {
            controller
                .visual_picker_target
                .as_ref()
                .and_then(|t| targets.iter().position(|c| c == t))
        })
        .or_else(|| targets.iter().position(|t| !allowances.contains(t)))
        .unwrap_or(0)
}

/// Maps a keyboard-navigable target index in the Window/Display Share popover
/// to its direct child index inside `share-target-list` (accounting for the
/// `"This workspace"` and `"Displays"` section headings).
pub(crate) fn visual_share_scroll_child_index(active_window_count: usize, row: usize) -> usize {
    if active_window_count == 0 {
        // Child 0 is the "Displays" heading.
        1 + row
    } else if row < active_window_count {
        // Child 0 is "This workspace", followed directly by active windows.
        1 + row
    } else {
        // After active windows, one child is the "Displays" heading, then displays.
        2 + row
    }
}

pub(super) fn requested_window<'a>(
    controller: &'a AgentRenderSnapshot,
    req: &agent::ShareRequest,
) -> Option<&'a agent::controller::ShareableWindow> {
    if !matches!(
        req.kind.as_str(),
        SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW | SHARE_KIND_RECORD_WINDOW | SHARE_KIND_RECORD_SOUND
    ) {
        return None;
    }
    let id = normalize_window_id(req.target.as_deref()?);
    controller
        .shareable_windows
        .iter()
        .find(|w| !id.is_empty() && normalize_window_id(&w.id) == id)
}

/// Resolves a trusted target label for an inline visual Share card from the
/// shell's own Fulcrum control snapshot, falling back to `None` (which lets
/// `ShareRequest::prompt_copy_with_label` fall back to Lever's label).
pub(super) fn trusted_share_request_label(
    controller: &AgentRenderSnapshot,
    req: &agent::ShareRequest,
) -> Option<String> {
    let target = req.target.as_deref()?.trim();
    if target.is_empty() {
        return None;
    }
    match req.kind.as_str() {
        SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW | SHARE_KIND_RECORD_WINDOW | SHARE_KIND_RECORD_SOUND => {
            let w = requested_window(controller, req)?;
            let short = w.short_label();
            if let Some(detail) = w.detail_label() {
                Some(format!("{short} — {detail}"))
            } else if w.personal && w.workspace > 0 {
                Some(format!("{short} — Workspace {}", w.workspace))
            } else {
                Some(short)
            }
        }
        SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY | SHARE_KIND_RECORD_DISPLAY => controller
            .shareable_displays
            .iter()
            .find(|d| d.as_str() == target)
            .cloned(),
        _ => None,
    }
}

struct ShareChipSpec {
    chip_id: SharedString,
    clear_id: SharedString,
    kind_icon: &'static str,
    label: String,
    accent: bool,
    scope_text: &'static str,
    live: bool,
    /// The menu it opens, if it has one.
    open_action: Option<ThreadAction>,
    clear_action: ThreadAction,
    open_control: String,
    clear_control: String,
}

impl ShareChipSpec {
    fn allowance_or_once(allowance: bool) -> &'static str {
        if allowance { "Allowed" } else { "Once" }
    }
}

impl AgentSurface {
    fn visual_target_short_label(controller: &AgentRenderSnapshot, target: &VisualShareTarget) -> String {
        match target {
            VisualShareTarget::Window(id) => controller
                .shareable_windows
                .iter()
                .find(|w| w.id == *id)
                .map_or_else(|| id.clone(), crate::agent::controller::ShareableWindow::short_label),
            VisualShareTarget::Display(name) => name.clone(),
        }
    }

    /// Unified split-pill chip for an active Share (Clipboard, Window, or Display)
    /// rendered in the top strip of the composer. Left side opens the matching
    /// Share popover; right `×` segment revokes that exact Share in one click.
    fn active_share_chip(&self, spec: ShareChipSpec, p: Palette, cx: &mut Context<Self>) -> Div {
        let ShareChipSpec {
            chip_id,
            clear_id,
            kind_icon,
            label,
            accent,
            scope_text,
            live,
            open_action,
            clear_action,
            open_control,
            clear_control,
        } = spec;
        let ink = style::accent_ink(p);
        let bg = if accent {
            style::mix(field_fill(p), ink, if p.is_dark() { 0.14 } else { 0.09 })
        } else {
            field_fill(p)
        };
        let border = if accent {
            style::mix(field_fill(p), ink, if p.is_dark() { 0.50 } else { 0.40 })
        } else {
            p.line
        };
        let allowance = accent;
        let opens = live && open_action.is_some();
        let open_click = open_action.clone();
        let open_enter = open_action.clone();
        let clear_click = clear_action.clone();
        let clear_enter = clear_action;
        let clear_name = format!("Stop sharing: {label}");

        div()
            .flex_none()
            .h(p.grow(26.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .flex()
            .items_center()
            .child(
                div()
                    .id(chip_id)
                    .relative()
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .h_full()
                    .pl(px(8.))
                    .pr(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .when(open_action.is_none(), style::keep_focus)
                    .when(open_action.is_some(), |d| {
                        d.tab_index(0)
                            .role(Role::Button)
                            .aria_label(format!("{label}, {scope_text}"))
                            .hover(|s| s.opacity(0.88))
                    })
                    .when(opens, gpui::Styled::cursor_pointer)
                    .child(
                        div()
                            .flex_none()
                            .child(icon(kind_icon, if allowance { ink } else { p.muted }, 13.)),
                    )
                    .child(
                        div()
                            .max_w(p.grow(140.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(p.interface.px(style::SMALL))
                            .font_weight(if allowance {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(rgb(p.text))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(p.interface.px(style::META))
                            .font_weight(if allowance {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if allowance { ink } else { p.muted }))
                            .child(format!("·  {scope_text}")),
                    )
                    .child(tracked(&self.frame, open_control, false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if live && let Some(open) = &open_click {
                            this.close_picker(true, w, cx);
                            this.action(open.clone(), w, cx);
                        }
                    }))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        if live && let Some(open) = &open_enter {
                            this.close_picker(true, w, cx);
                            this.action(open.clone(), w, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id(clear_id)
                    .role(Role::Button)
                    .aria_label(clear_name)
                    .relative()
                    .flex_none()
                    .w(px(26.))
                    .h_full()
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(icon("close", p.muted, 12.))
                    .child(tracked(&self.frame, clear_control, false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.action(clear_click.clone(), w, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.action(clear_enter.clone(), w, cx);
                    })),
            )
    }

    /// Top strip inside the composer showing active Shares (only rendered when
    /// at least one Share is active, keeping the idle composer to a single row).
    pub(super) fn active_shares_strip(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let live = match settings_line(state.configured(), state.no_harness(), state.connected()) {
            SettingsLine::Controls { live } => live,
            SettingsLine::Nothing | SettingsLine::Status => return None,
        };
        let mut chips: Vec<Div> = Vec::new();

        match controller.clipboard_share {
            ClipboardShareMode::Off => {}
            ClipboardShareMode::Once | ClipboardShareMode::Allowance => {
                let allowance = controller.clipboard_share == ClipboardShareMode::Allowance;
                chips.push(self.active_share_chip(
                    ShareChipSpec {
                        chip_id: "agent-share-clipboard-active".into(),
                        clear_id: "agent-share-clipboard-clear".into(),
                        kind_icon: "clipboard",
                        label: "Clipboard".into(),
                        accent: allowance,
                        scope_text: ShareChipSpec::allowance_or_once(allowance),
                        live,
                        open_action: Some(ThreadAction::ToggleShareMenu),
                        clear_action: ThreadAction::ClearClipboardShare,
                        open_control: "share-clipboard-active".into(),
                        clear_control: "share-clipboard-off".into(),
                    },
                    p,
                    cx,
                ));
            }
        }

        if controller.visual_allowances.len() >= 3 {
            let all_windows = controller
                .visual_allowances
                .iter()
                .all(|t| matches!(t, VisualShareTarget::Window(_)));
            let noun = if all_windows { "windows" } else { "screens" };
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: "agent-share-window-active".into(),
                    clear_id: "agent-share-window-clear".into(),
                    kind_icon: "application",
                    label: format!("{} {noun}", controller.visual_allowances.len()),
                    accent: true,
                    scope_text: "Allowed",
                    live,
                    open_action: Some(ThreadAction::ToggleVisualShareMenu),
                    clear_action: ThreadAction::ClearVisualShare,
                    open_control: "share-window-active".into(),
                    clear_control: "share-window-off".into(),
                },
                p,
                cx,
            ));
        } else if !controller.visual_allowances.is_empty() {
            for (idx, target) in controller.visual_allowances.iter().enumerate() {
                let kind_icon = match target {
                    VisualShareTarget::Window(_) => "application",
                    VisualShareTarget::Display(_) => "display",
                };
                let label = Self::visual_target_short_label(controller, target);
                let revoke = ThreadAction::RevokeVisualAllowance(target.clone());
                let clear_control = if controller.visual_allowances.len() == 1 {
                    "share-window-off".to_string()
                } else {
                    control_id(&revoke)
                };
                chips.push(self.active_share_chip(
                    ShareChipSpec {
                        chip_id: SharedString::from(format!("agent-share-window-active-{idx}")),
                        clear_id: SharedString::from(format!("agent-share-window-clear-{idx}")),
                        kind_icon,
                        label,
                        accent: true,
                        scope_text: "Allowed",
                        live,
                        open_action: Some(ThreadAction::ToggleVisualShareMenu),
                        clear_action: revoke,
                        open_control: if idx == 0 {
                            "share-window-active".into()
                        } else {
                            format!("share-window-active-{idx}")
                        },
                        clear_control,
                    },
                    p,
                    cx,
                ));
            }
        } else if let VisualShareMode::Once(target) | VisualShareMode::Allowance(target) = &controller.visual_share {
            let allowance = controller.visual_share.is_allowance();
            let kind_icon = match target {
                VisualShareTarget::Window(_) => "application",
                VisualShareTarget::Display(_) => "display",
            };
            let label = Self::visual_target_short_label(controller, target);
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: "agent-share-window-active".into(),
                    clear_id: "agent-share-window-clear".into(),
                    kind_icon,
                    label,
                    accent: allowance,
                    scope_text: ShareChipSpec::allowance_or_once(allowance),
                    live,
                    open_action: Some(ThreadAction::ToggleVisualShareMenu),
                    clear_action: ThreadAction::ClearVisualShare,
                    open_control: "share-window-active".into(),
                    clear_control: "share-window-off".into(),
                },
                p,
                cx,
            ));
        }

        if !controller.visual_allowances.is_empty()
            && let VisualShareMode::Once(target) = &controller.visual_share
        {
            let kind_icon = match target {
                VisualShareTarget::Window(_) => "application",
                VisualShareTarget::Display(_) => "display",
            };
            let label = Self::visual_target_short_label(controller, target);
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: "agent-share-window-once-active".into(),
                    clear_id: "agent-share-window-once-clear".into(),
                    kind_icon,
                    label,
                    accent: false,
                    scope_text: "Once",
                    live,
                    open_action: Some(ThreadAction::ToggleVisualShareMenu),
                    clear_action: ThreadAction::ClearVisualShare,
                    open_control: "share-window-once-active".into(),
                    clear_control: "share-window-off".into(),
                },
                p,
                cx,
            ));
        }

        let records_sound = |thread: &str| state.has_allowance(thread, ShareKind::DesktopSound, None);
        if state.thread().is_some_and(records_sound) {
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: "agent-share-sound-active".into(),
                    clear_id: "agent-share-sound-clear".into(),
                    kind_icon: "video",
                    label: "Record desktop sound".into(),
                    accent: true,
                    scope_text: "Allowed",
                    live,
                    open_action: None,
                    clear_action: ThreadAction::ClearDesktopSoundShare,
                    open_control: "share-sound-active".into(),
                    clear_control: "share-sound-off".into(),
                },
                p,
                cx,
            ));
        }

        let has_staged_once_use = controller
            .staged_once_use
            .as_ref()
            .is_some_and(|t| !controller.use_allowances.contains(t) && !controller.live_turn_uses.contains(t));
        if controller.use_allowances.len() >= 3 {
            let all_windows = controller
                .use_allowances
                .iter()
                .all(|t| matches!(t, VisualShareTarget::Window(_)));
            let noun = if all_windows { "windows" } else { "screens" };
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: "agent-share-use-active".into(),
                    clear_id: "agent-share-use-clear".into(),
                    kind_icon: "pointer",
                    label: format!("Use {} {noun}", controller.use_allowances.len()),
                    accent: true,
                    scope_text: "Allowed",
                    live,
                    open_action: Some(ThreadAction::ToggleUseShareMenu),
                    clear_action: ThreadAction::ClearUseShare,
                    open_control: "share-use-active".into(),
                    clear_control: "share-use-off".into(),
                },
                p,
                cx,
            ));
        } else if !controller.use_allowances.is_empty() {
            for (idx, target) in controller.use_allowances.iter().enumerate() {
                let label = format!("Use {}", Self::visual_target_short_label(controller, target));
                let revoke = ThreadAction::RevokeUseShare(target.clone());
                let clear_control = if controller.use_allowances.len() == 1
                    && controller.live_turn_uses.is_empty()
                    && !has_staged_once_use
                {
                    "share-use-off".to_string()
                } else {
                    control_id(&revoke)
                };
                chips.push(self.active_share_chip(
                    ShareChipSpec {
                        chip_id: SharedString::from(format!("agent-share-use-active-{idx}")),
                        clear_id: SharedString::from(format!("agent-share-use-clear-{idx}")),
                        kind_icon: "pointer",
                        label,
                        accent: true,
                        scope_text: "Allowed",
                        live,
                        open_action: Some(ThreadAction::ToggleUseShareMenu),
                        clear_action: revoke,
                        open_control: if idx == 0 {
                            "share-use-active".into()
                        } else {
                            format!("share-use-active-{idx}")
                        },
                        clear_control,
                    },
                    p,
                    cx,
                ));
            }
        }

        for (idx, target) in controller.live_turn_uses.iter().enumerate() {
            let label = format!("Use {}", Self::visual_target_short_label(controller, target));
            let revoke = ThreadAction::RevokeUseShare(target.clone());
            let clear_control =
                if controller.use_allowances.is_empty() && controller.live_turn_uses.len() == 1 && !has_staged_once_use
                {
                    "share-use-off".to_string()
                } else {
                    control_id(&revoke)
                };
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: SharedString::from(format!("agent-share-use-turn-{idx}")),
                    clear_id: SharedString::from(format!("agent-share-use-turn-clear-{idx}")),
                    kind_icon: "pointer",
                    label,
                    accent: true,
                    scope_text: "This turn",
                    live,
                    open_action: Some(ThreadAction::ToggleUseShareMenu),
                    clear_action: revoke,
                    open_control: if controller.use_allowances.is_empty() && idx == 0 {
                        "share-use-active".into()
                    } else {
                        format!("share-use-turn-{idx}")
                    },
                    clear_control,
                },
                p,
                cx,
            ));
        }

        if let Some(target) = controller.staged_once_use.as_ref()
            && !controller.use_allowances.contains(target)
            && !controller.live_turn_uses.contains(target)
        {
            let label = format!("Use {}", Self::visual_target_short_label(controller, target));
            let clear_control = if controller.use_allowances.is_empty() && controller.live_turn_uses.is_empty() {
                "share-use-off".to_string()
            } else {
                "share-use-once-off".to_string()
            };
            chips.push(self.active_share_chip(
                ShareChipSpec {
                    chip_id: "agent-share-use-once-active".into(),
                    clear_id: "agent-share-use-once-clear".into(),
                    kind_icon: "pointer",
                    label,
                    accent: false,
                    scope_text: "Once",
                    live,
                    open_action: Some(ThreadAction::ToggleUseShareMenu),
                    clear_action: ThreadAction::RevokeUseShare(target.clone()),
                    open_control: "share-use-once-active".into(),
                    clear_control,
                },
                p,
                cx,
            ));
        }

        if chips.is_empty() {
            return None;
        }
        Some(
            div()
                .w_full()
                .px(px(12.))
                .pt(px(8.))
                .pb(px(7.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .children(chips),
        )
    }

    pub(super) fn share_trigger(
        button: Stateful<Div>,
        label: &'static str,
        menu: ShareMenuKind,
        open_menu: Option<ShareMenuKind>,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = open_menu == Some(menu);
        let activate = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            let action = match menu {
                ShareMenuKind::Clipboard => ThreadAction::ToggleShareMenu,
                ShareMenuKind::Visual => ThreadAction::ToggleVisualShareMenu,
                ShareMenuKind::Use => ThreadAction::ToggleUseShareMenu,
            };
            this.close_picker(true, w, cx);
            this.action(action, w, cx);
        };
        button
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!live)
            .aria_expanded(open)
            .when(!live, |d| style::keep_focus(d.opacity(0.5)))
            .when(live, |d| {
                d.tab_index(0)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, w, cx| activate(this, w, cx)))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                        if event.keystroke.key != "enter" || event.keystroke.modifiers != Modifiers::default() {
                            return;
                        }
                        cx.stop_propagation();
                        if event.is_held {
                            return;
                        }
                        if open {
                            this.activate_share_menu_row(false, w, cx);
                        } else {
                            activate(this, w, cx);
                        }
                    }))
            })
    }

    /// Quiet icon-only Share triggers sitting inline on the composer's single
    /// bottom toolbar right beside Send/Stop (no stacked pill row when idle).
    pub(super) fn share_trigger_buttons(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        if !state.thread_options_available() || state.instance_unusable().is_some() {
            return None;
        }
        let live = match settings_line(state.configured(), state.no_harness(), state.connected()) {
            SettingsLine::Controls { live } => live,
            SettingsLine::Nothing | SettingsLine::Status => return None,
        };
        let ink = style::accent_ink(p);
        let clip_active = controller.clipboard_share != ClipboardShareMode::Off;
        let clip_allowed = controller.clipboard_share == ClipboardShareMode::Allowance;

        let win_active = controller.visual_share != VisualShareMode::Off || !controller.visual_allowances.is_empty();
        let win_allowed = controller.visual_share.is_allowance() || !controller.visual_allowances.is_empty();

        let use_active = controller.use_share != VisualShareMode::Off
            || controller.staged_once_use.is_some()
            || !controller.use_allowances.is_empty()
            || !controller.live_turn_uses.is_empty();
        let use_allowed = controller.use_share.is_allowance()
            || !controller.use_allowances.is_empty()
            || !controller.live_turn_uses.is_empty();

        let trigger = |id: &'static str,
                       icon_name: &'static str,
                       tip: &'static str,
                       control: &'static str,
                       menu: ShareMenuKind,
                       active: bool,
                       allowed: bool,
                       cx: &mut Context<Self>| {
            let open = controller.share_menu == Some(menu);
            let icon_color = if allowed {
                ink
            } else if open {
                p.text
            } else {
                p.muted
            };
            let bg = if allowed {
                Some(style::mix(field_fill(p), ink, if p.is_dark() { 0.14 } else { 0.09 }))
            } else if open {
                Some(if p.is_dark() {
                    style::mix(field_fill(p), p.text, 0.11)
                } else {
                    p.surface
                })
            } else if active {
                Some(if p.is_dark() {
                    style::mix(field_fill(p), p.text, 0.06)
                } else {
                    p.surface
                })
            } else {
                None
            };
            let border = if allowed {
                rgb(style::mix(field_fill(p), ink, if p.is_dark() { 0.35 } else { 0.28 })).into()
            } else if open {
                rgb(style::mix(p.line, p.text, 0.30)).into()
            } else if active {
                rgb(p.line).into()
            } else {
                transparent_black()
            };
            let button = div()
                .id(id)
                .relative()
                .flex_none()
                .size(px(26.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(border)
                .when_some(bg, |d, c| d.bg(rgb(c)))
                .flex()
                .items_center()
                .justify_center()
                .when(live, |d| d.hover(move |s| s.bg(rgb(style::hover_fill(p)))))
                .focus(style::button_focus(p))
                .child(icon(icon_name, icon_color, 16.))
                .child(tracked(&self.frame, control.into(), false))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into());
            Self::share_trigger(button, tip, menu, controller.share_menu, live, cx)
        };

        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(trigger(
                    "agent-share-clipboard",
                    "clipboard",
                    "Share clipboard",
                    "share-clipboard",
                    ShareMenuKind::Clipboard,
                    clip_active,
                    clip_allowed,
                    cx,
                ))
                .child(trigger(
                    "agent-share-window",
                    "display",
                    "Share window or display",
                    "share-window",
                    ShareMenuKind::Visual,
                    win_active,
                    win_allowed,
                    cx,
                ))
                .child(trigger(
                    "agent-share-use",
                    "pointer",
                    "Use window or display",
                    "share-use",
                    ShareMenuKind::Use,
                    use_active,
                    use_allowed,
                    cx,
                )),
        )
    }

    /// Capturable targets shown in the Window/Display Share popover in keyboard
    /// navigation order: windows on the active workspace first, then displays.
    pub(super) fn visual_share_capturable_targets(controller: &AgentRenderSnapshot) -> Vec<VisualShareTarget> {
        let mut out: Vec<VisualShareTarget> = controller
            .shareable_windows
            .iter()
            .filter(|w| w.workspace == controller.active_workspace)
            .map(|w| VisualShareTarget::Window(w.id.clone()))
            .collect();
        out.extend(
            controller
                .shareable_displays
                .iter()
                .cloned()
                .map(VisualShareTarget::Display),
        );
        out
    }

    /// Footer key hint bar shared by both Share popovers, with clear weight and
    /// colour separation between keycaps and actions.
    fn share_menu_footer(hints: &[(&'static str, &'static str)], p: Palette) -> Div {
        let mut bar = div()
            .debug_selector(|| "share-menu-keys".into())
            .mx(px(2.))
            .mt(px(4.))
            .px(px(6.))
            .pt(px(9.))
            .pb(px(4.))
            .flex()
            .items_center()
            .flex_wrap()
            .gap_x(px(10.))
            .gap_y(px(4.));
        for &(key, verb) in hints {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(rgb(style::mix(p.elevated(), p.line, 0.35)))
                            .font(literal_font(p.mono))
                            .text_size(p.mono.px(10.5))
                            .text_color(rgb(p.text))
                            .child(key),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(style::META))
                            .text_color(rgb(p.muted))
                            .child(verb),
                    ),
            );
        }
        bar
    }

    /// Compact 2-choice popover opened by the composer's Clipboard Share control.
    pub(super) fn share_menu_panel(
        &self,
        controller: &AgentRenderSnapshot,
        short: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = style::accent_ink(p);
        let highlighted = self.share_menu_row.min(1);
        let active_mode = controller.clipboard_share;
        let border = style::mix(p.line, p.text, if p.is_dark() { 0.16 } else { 0.14 });

        let focus_fill = style::popover_row_focus(p);
        let focus_bar = style::mix(p.muted, p.text, 0.55);

        let row = |idx: usize,
                   id: &'static str,
                   label: &'static str,
                   detail: &'static str,
                   mode: ClipboardShareMode,
                   cx: &mut Context<Self>| {
            let is_highlighted = highlighted == idx;
            let is_active = active_mode == mode;
            let action_click = ThreadAction::PickClipboardShare(mode);
            let action_enter = ThreadAction::PickClipboardShare(mode);
            let control = control_id(&action_click);

            div()
                .id(id)
                .relative()
                .tab_index(0)
                .w_full()
                .pl(px(8.))
                .pr(px(8.))
                .py(px(7.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .when(is_highlighted, |d| d.bg(rgb(focus_fill)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(focus_fill)))
                .focus(move |s| s.border_color(rgb(p.focus)).bg(rgb(focus_fill)))
                .when(is_highlighted, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(6.))
                            .bottom(px(6.))
                            .w(px(2.))
                            .rounded_full()
                            .bg(rgb(focus_bar)),
                    )
                })
                .child(
                    div()
                        .text_size(p.interface.px(style::UI))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .child(label),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(detail),
                        )
                        .when(is_active, |d| d.child(icon("check", ink, 13.))),
                )
                .child(tracked(&self.frame, control, false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.action(action_click.clone(), w, cx);
                }))
                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    this.action(action_enter.clone(), w, cx);
                }))
        };

        div()
            .w_full()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(border))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(5.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(p.interface.px(style::UI))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .child("Share clipboard"),
                            )
                            .when(active_mode != ClipboardShareMode::Off, |h| {
                                h.child(
                                    div()
                                        .id("share-clipboard-menu-stop")
                                        .relative()
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(style::RADIUS_S))
                                        .cursor_pointer()
                                        .text_size(p.interface.px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.muted))
                                        .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(style::hover_fill(p))))
                                        .child("Stop sharing")
                                        .child(tracked(&self.frame, "share-clipboard-off".into(), false))
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.action(ThreadAction::ClearClipboardShare, w, cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(style::META))
                            .text_color(rgb(p.muted))
                            .child(if short {
                                "Includes highlighted text"
                            } else {
                                "Includes your clipboard and highlighted selection"
                            }),
                    ),
            )
            .child(row(
                0,
                "share-menu-once",
                "Share once",
                "Next message only",
                ClipboardShareMode::Once,
                cx,
            ))
            .child(row(
                1,
                "share-menu-allowance",
                "Allow in thread",
                "Until switched off",
                ClipboardShareMode::Allowance,
                cx,
            ))
            .when(!short, |panel| {
                panel.child(Self::share_menu_footer(
                    &[("↑↓", "move"), ("Enter", "pick"), ("Esc", "close")],
                    p,
                ))
            })
    }

    /// Targets currently requested by a waiting inline Share card in this thread.
    pub(super) fn waiting_visual_request_targets(
        controller: &AgentRenderSnapshot,
        use_mode: bool,
    ) -> Vec<VisualShareTarget> {
        let mut out = Vec::new();
        for turn in controller.state.turns() {
            for req in &turn.share_requests {
                if agent::share_request_view(&turn.state, req) != agent::RequestView::Waiting {
                    continue;
                }
                if let Some(target) = req.target.as_deref() {
                    match (use_mode, req.kind.as_str()) {
                        (false, SHARE_KIND_WINDOW) | (true, SHARE_KIND_USE_WINDOW) => {
                            out.push(VisualShareTarget::Window(normalize_window_id(target)));
                        }
                        (false, SHARE_KIND_DISPLAY) | (true, SHARE_KIND_USE_DISPLAY) => {
                            out.push(VisualShareTarget::Display(target.to_string()));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    /// Unified single-list Window & Display Share popover (used for both capture
    /// shares when `use_mode == false` and use shares when `use_mode == true`).
    pub(super) fn visual_share_menu_panel(
        &self,
        controller: &AgentRenderSnapshot,
        use_mode: bool,
        short: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = style::accent_ink(p);
        let border = style::mix(p.line, p.text, if p.is_dark() { 0.16 } else { 0.14 });
        let capturable_targets = Self::visual_share_capturable_targets(controller);
        let capturable_count = capturable_targets.len();
        let highlighted = if capturable_count == 0 {
            usize::MAX
        } else {
            self.share_menu_row.min(capturable_count - 1)
        };
        let active_allowances = if use_mode {
            &controller.use_allowances
        } else {
            &controller.visual_allowances
        };
        let highlighted_is_allowed = capturable_targets.get(highlighted).is_some_and(|t| {
            active_allowances.contains(t)
                || (use_mode
                    && (controller.live_turn_uses.contains(t) || controller.staged_once_use.as_ref() == Some(t)))
        });
        let requested_targets = Self::waiting_visual_request_targets(controller, use_mode);

        let active_windows: Vec<_> = controller
            .shareable_windows
            .iter()
            .filter(|w| w.workspace == controller.active_workspace)
            .collect();
        let other_windows: Vec<_> = controller
            .shareable_windows
            .iter()
            .filter(|w| w.workspace != controller.active_workspace)
            .collect();

        let title_text = if use_mode {
            "Use window or display"
        } else {
            "Share window or display"
        };
        let subtitle_text = if use_mode {
            "Once: this turn only  ·  Allow: until switched off or closed"
        } else {
            "Once: next message only  ·  Allow: until switched off or closed"
        };

        let mut panel = div()
            .w_full()
            .min_h_0()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(border))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(5.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(p.interface.px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(title_text),
                    )
                    .when(!short, |heading| {
                        heading.child(
                            div()
                                .text_size(p.interface.px(style::META))
                                .text_color(rgb(p.muted))
                                .child(subtitle_text),
                        )
                    }),
            );

        if active_windows.is_empty() && controller.shareable_displays.is_empty() && other_windows.is_empty() {
            panel = panel.child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(if use_mode {
                        "No windows or displays available to use."
                    } else {
                        "No windows or displays available to capture."
                    }),
            );
            return panel.child(Self::share_menu_footer(&[("Esc", "close")], p));
        }

        let mut scroll_rows = div()
            .id(if use_mode {
                "share-use-target-list"
            } else {
                "share-target-list"
            })
            .max_h(px(380.))
            .overflow_y_scroll()
            .track_scroll(&self.share_menu_scroll)
            .flex()
            .flex_col()
            .gap(px(4.));

        let mut nav_idx = 0usize;

        let build_capturable_row = |nav_idx: usize,
                                    row_id: SharedString,
                                    kind_icon: &'static str,
                                    title: String,
                                    subtitle: Option<String>,
                                    target: VisualShareTarget,
                                    is_allowed: bool,
                                    is_turn_live: bool,
                                    is_once: bool,
                                    is_requested: bool,
                                    is_highlighted: bool,
                                    cx: &mut Context<Self>| {
            let select_click = ThreadAction::SelectVisualTarget(target.clone());
            let select_control = control_id(&select_click);
            let once_action = if use_mode {
                ThreadAction::PickUseShare {
                    target: target.clone(),
                    scope: ShareScope::Once,
                }
            } else {
                ThreadAction::PickVisualShare {
                    target: target.clone(),
                    scope: ShareScope::Once,
                }
            };
            let once_click = once_action.clone();
            let once_enter = once_action.clone();
            let once_control = control_id(&once_action);
            let allow_action = if use_mode {
                ThreadAction::PickUseShare {
                    target: target.clone(),
                    scope: ShareScope::Allowance,
                }
            } else {
                ThreadAction::PickVisualShare {
                    target: target.clone(),
                    scope: ShareScope::Allowance,
                }
            };
            let allow_upgrade = allow_action.clone();
            let allow_upgrade_enter = allow_action.clone();
            let allow_click = allow_action.clone();
            let allow_enter = allow_action.clone();
            let allow_control = control_id(&allow_action);
            let revoke_action = if use_mode {
                ThreadAction::RevokeUseShare(target.clone())
            } else {
                ThreadAction::RevokeVisualAllowance(target.clone())
            };
            let revoke_click = revoke_action.clone();
            let revoke_enter = revoke_action.clone();
            let revoke_control = control_id(&revoke_action);
            let clear_once_action = if use_mode {
                ThreadAction::RevokeUseShare(target.clone())
            } else {
                ThreadAction::ClearVisualShare
            };
            let clear_once_click = clear_once_action.clone();
            let clear_once_enter = clear_once_action;
            let clear_once_control = if use_mode {
                "share-use-popover-once-off".to_string()
            } else {
                "share-window-off".to_string()
            };
            let focus_fill = style::popover_row_focus(p);
            let focus_bar = style::mix(p.muted, p.text, 0.55);
            let is_live_granted = is_allowed || is_turn_live;
            let row_click_action = if is_live_granted { select_click } else { once_action };
            let row_bg = if is_highlighted {
                Some(focus_fill)
            } else if is_live_granted {
                Some(style::mix(p.elevated(), ink, if p.is_dark() { 0.10 } else { 0.08 }))
            } else {
                None
            };
            let row_border = transparent_black();

            div()
                .id(row_id.clone())
                .relative()
                .w_full()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(row_border)
                .when_some(row_bg, |d, c| d.bg(rgb(c)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(focus_fill)))
                .when(is_highlighted, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(7.))
                            .bottom(px(7.))
                            .w(px(2.))
                            .rounded_full()
                            .bg(rgb(focus_bar)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_none().child(icon(
                            kind_icon,
                            if is_live_granted { ink } else { p.muted },
                            15.,
                        )))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(p.interface.px(style::UI))
                                                .font_weight(if is_live_granted {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(rgb(p.text))
                                                .child(title),
                                        )
                                        .when(is_requested && !is_live_granted, |row| {
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .px(px(5.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(rgb(style::mix(p.elevated(), p.warning(), 0.16)))
                                                    .text_size(p.interface.px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(p.warning()))
                                                    .child("Requested"),
                                            )
                                        }),
                                )
                                .when_some(subtitle, |col, detail| {
                                    col.child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(p.interface.px(style::SMALL))
                                            .text_color(rgb(p.muted))
                                            .child(detail),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(is_live_granted, |right| {
                            right
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(div().size(px(6.)).rounded_full().bg(rgb(ink)))
                                        .child(
                                            div()
                                                .text_size(p.interface.px(style::META))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(ink))
                                                .child(if is_allowed { "Allowed" } else { "This turn" }),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-revoke")))
                                        .relative()
                                        .tab_index(0)
                                        .size(px(style::CONTROL))
                                        .rounded(px(style::RADIUS_S))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(move |s| s.border_1().border_color(rgb(p.focus)))
                                        .child(icon("close", p.muted, 12.))
                                        .child(tracked(&self.frame, revoke_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(revoke_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(revoke_enter.clone(), w, cx);
                                        })),
                                )
                        })
                        .when(!is_live_granted && is_once, |right| {
                            right
                                .child(
                                    div()
                                        .text_size(p.interface.px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.muted))
                                        .child("Once"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-upgrade-allow")))
                                        .relative()
                                        .tab_index(0)
                                        .h(p.grow(26.))
                                        .px(px(8.))
                                        .rounded(px(style::RADIUS_S))
                                        .border_1()
                                        .border_color(transparent_black())
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(p.interface.px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.muted))
                                        .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
                                        .focus(style::button_focus(p))
                                        .child("Allow")
                                        .child(tracked(&self.frame, allow_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_upgrade.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_upgrade_enter.clone(), w, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-clear-once")))
                                        .relative()
                                        .tab_index(0)
                                        .size(px(style::CONTROL))
                                        .rounded(px(style::RADIUS_S))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(move |s| s.border_1().border_color(rgb(p.focus)))
                                        .child(icon("close", p.muted, 12.))
                                        .child(tracked(&self.frame, clear_once_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(clear_once_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(clear_once_enter.clone(), w, cx);
                                        })),
                                )
                        })
                        .when(!is_live_granted && !is_once, |right| {
                            right
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-once-{nav_idx}")))
                                        .relative()
                                        .tab_index(0)
                                        .h(p.grow(26.))
                                        .px(px(9.))
                                        .rounded(px(style::RADIUS_S))
                                        .bg(rgb(style::popover_primary_fill(p, is_highlighted)))
                                        .border_1()
                                        .border_color(transparent_black())
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(p.interface.px(style::META))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.text))
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(style::button_focus(p))
                                        .child("Once")
                                        .child(tracked(&self.frame, once_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(once_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(once_enter.clone(), w, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-allow-{nav_idx}")))
                                        .relative()
                                        .tab_index(0)
                                        .h(p.grow(26.))
                                        .px(px(8.))
                                        .rounded(px(style::RADIUS_S))
                                        .border_1()
                                        .border_color(transparent_black())
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(p.interface.px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(style::accent_ink(p)))
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(style::button_focus(p))
                                        .child("Allow")
                                        .child(tracked(&self.frame, allow_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_enter.clone(), w, cx);
                                        })),
                                )
                        }),
                )
                .child(tracked(&self.frame, select_control, false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.share_menu_row = nav_idx;
                    this.action(row_click_action.clone(), w, cx);
                }))
        };

        if !active_windows.is_empty() {
            scroll_rows = scroll_rows.child(
                div()
                    .px(px(8.))
                    .pt(px(2.))
                    .pb(px(1.))
                    .text_size(p.interface.px(style::META))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child("This workspace"),
            );
            for (idx, w) in active_windows.iter().enumerate() {
                let target = VisualShareTarget::Window(w.id.clone());
                let is_allowed = active_allowances.contains(&target);
                let is_turn_live = use_mode && controller.live_turn_uses.contains(&target);
                let is_once = if use_mode {
                    controller.staged_once_use.as_ref() == Some(&target)
                } else {
                    matches!(&controller.visual_share, VisualShareMode::Once(t) if *t == target)
                };
                let is_active = controller.active_window_id.as_deref() == Some(w.id.as_str());
                let norm_target = VisualShareTarget::Window(normalize_window_id(&w.id));
                let is_requested = requested_targets.contains(&norm_target);
                let is_highlighted = highlighted == nav_idx;
                let detail = match (w.detail_label(), is_active && !is_allowed && !is_turn_live && !is_once) {
                    (Some(d), true) => Some(format!("{d} · Active")),
                    (Some(d), false) => Some(d),
                    (None, true) => Some("Active".into()),
                    (None, false) => None,
                };
                let row = build_capturable_row(
                    nav_idx,
                    SharedString::from(format!("share-target-win-{idx}")),
                    "application",
                    w.short_label(),
                    detail,
                    target,
                    is_allowed,
                    is_turn_live,
                    is_once,
                    is_requested,
                    is_highlighted,
                    cx,
                );
                scroll_rows = scroll_rows.child(row);
                nav_idx += 1;
            }
        }

        if !controller.shareable_displays.is_empty() {
            let mut displays_header = div()
                .px(px(8.))
                .pb(px(1.))
                .text_size(p.interface.px(style::META))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .child("Displays");
            if !active_windows.is_empty() {
                displays_header = displays_header.mt(px(8.)).pt(px(6.));
            }
            scroll_rows = scroll_rows.child(displays_header);
            for (idx, display) in controller.shareable_displays.iter().enumerate() {
                let target = VisualShareTarget::Display(display.clone());
                let is_allowed = active_allowances.contains(&target);
                let is_turn_live = use_mode && controller.live_turn_uses.contains(&target);
                let is_once = if use_mode {
                    controller.staged_once_use.as_ref() == Some(&target)
                } else {
                    matches!(&controller.visual_share, VisualShareMode::Once(t) if *t == target)
                };
                let is_requested = requested_targets.contains(&target);
                let is_highlighted = highlighted == nav_idx;
                let row = build_capturable_row(
                    nav_idx,
                    SharedString::from(format!("share-target-disp-{idx}")),
                    "display",
                    display.clone(),
                    Some(if use_mode {
                        "App windows on this display".into()
                    } else {
                        "Whole display".into()
                    }),
                    target,
                    is_allowed,
                    is_turn_live,
                    is_once,
                    is_requested,
                    is_highlighted,
                    cx,
                );
                scroll_rows = scroll_rows.child(row);
                nav_idx += 1;
            }
        }

        if !other_windows.is_empty() {
            let caption_ink = style::mix(p.elevated(), p.muted, 0.72);
            let mut section = div().mt(px(8.)).pt(px(6.)).flex().flex_col().gap(px(2.)).child(
                div()
                    .px(px(8.))
                    .pb(px(1.))
                    .text_size(p.interface.px(style::META))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child("Other workspaces"),
            );
            for (idx, w) in other_windows.iter().enumerate() {
                let target = VisualShareTarget::Window(w.id.clone());
                let is_allowed = active_allowances.contains(&target);
                let is_turn_live = use_mode && controller.live_turn_uses.contains(&target);
                let is_live_granted = is_allowed || is_turn_live;
                let revoke_action = if use_mode {
                    ThreadAction::RevokeUseShare(target)
                } else {
                    ThreadAction::RevokeVisualAllowance(target)
                };
                let revoke_click = revoke_action.clone();
                let revoke_enter = revoke_action.clone();
                let revoke_control = control_id(&revoke_action);
                let short = w.short_label();
                let detail = w.detail_label();
                let row_id = SharedString::from(format!("share-target-other-{idx}"));
                section = section.child(
                    div()
                        .id(row_id.clone())
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .when(is_live_granted, |d| {
                            d.bg(rgb(style::mix(
                                p.elevated(),
                                ink,
                                if p.is_dark() { 0.10 } else { 0.08 },
                            )))
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_none().child(icon(
                                    "application",
                                    if is_live_granted { ink } else { p.muted },
                                    15.,
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .w_full()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(p.interface.px(style::UI))
                                                .font_weight(if is_live_granted {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(rgb(if is_live_granted { p.text } else { p.muted }))
                                                .child(short),
                                        )
                                        .when_some(detail, |col, title| {
                                            col.child(
                                                div()
                                                    .w_full()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .text_size(p.interface.px(style::SMALL))
                                                    .text_color(rgb(if is_live_granted {
                                                        p.muted
                                                    } else {
                                                        caption_ink
                                                    }))
                                                    .child(title),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(p.interface.px(style::META))
                                        .text_color(rgb(p.muted))
                                        .child(format!("Workspace {}", w.workspace)),
                                )
                                .when(is_live_granted, |right| {
                                    right
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .child(div().size(px(6.)).rounded_full().bg(rgb(ink)))
                                                .child(
                                                    div()
                                                        .text_size(p.interface.px(style::META))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(ink))
                                                        .child(if is_allowed { "Allowed" } else { "This turn" }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("{row_id}-revoke")))
                                                .relative()
                                                .tab_index(0)
                                                .size(px(style::CONTROL))
                                                .rounded(px(style::RADIUS_S))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(rgb(p.surface)))
                                                .focus(move |s| s.border_1().border_color(rgb(p.focus)))
                                                .child(icon("close", p.muted, 12.))
                                                .child(tracked(&self.frame, revoke_control.clone(), false))
                                                .on_click(cx.listener(move |this, _, w, cx| {
                                                    cx.stop_propagation();
                                                    this.action(revoke_click.clone(), w, cx);
                                                }))
                                                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                                    cx.stop_propagation();
                                                    this.action(revoke_enter.clone(), w, cx);
                                                })),
                                        )
                                }),
                        ),
                );
            }
            section = section.child(
                div()
                    .px(px(8.))
                    .pt(px(1.))
                    .pb(px(1.))
                    .text_size(p.interface.px(style::META))
                    .text_color(rgb(caption_ink))
                    .child(if use_mode {
                        "Switch to that workspace to use its windows."
                    } else {
                        "Switch to that workspace to share its windows."
                    }),
            );
            scroll_rows = scroll_rows.child(section);
        }

        let footer_hints: &[(&str, &str)] = if highlighted_is_allowed {
            &[("↑↓", "move"), ("Enter", "once"), ("Del", "revoke"), ("Esc", "close")]
        } else {
            &[
                ("↑↓", "move"),
                ("Enter", "once"),
                ("Shift+Enter", "allow"),
                ("Esc", "close"),
            ]
        };

        panel = panel.child(
            div()
                .relative()
                .min_h_0()
                .flex()
                .flex_col()
                .child(scroll_rows)
                .child(controls::overflow(
                    self.share_menu_scroll.clone(),
                    p.elevated(),
                    p,
                    false,
                )),
        );
        panel.when(!short, |panel| panel.child(Self::share_menu_footer(footer_hints, p)))
    }

    /// The picker over the message box: the person's harnesses on a rail,
    /// the providers of the harness picked, the Models of the provider
    /// picked or of a search through every harness, the effort levels of
    /// the thread's Model, the thread's mode, and where Models come from.
    pub(super) fn step_share_menu(&mut self, up: bool, cx: &mut Context<Self>) -> bool {
        if self.picker_open {
            return false;
        }
        let snap = self.model.read(cx).agent.render_snapshot();
        let rows = match snap.share_menu {
            Some(ShareMenuKind::Clipboard) => 2,
            Some(ShareMenuKind::Visual | ShareMenuKind::Use) => Self::visual_share_capturable_targets(&snap).len(),
            None => return false,
        };
        if rows > 0 {
            self.share_menu_row = stepped_row(self.share_menu_row, rows, up);
            if matches!(snap.share_menu, Some(ShareMenuKind::Visual | ShareMenuKind::Use)) {
                let active_windows = snap
                    .shareable_windows
                    .iter()
                    .filter(|w| w.workspace == snap.active_workspace)
                    .count();
                self.share_menu_scroll
                    .scroll_to_item(visual_share_scroll_child_index(active_windows, self.share_menu_row));
            }
            cx.notify();
        }
        true
    }

    /// Activates the highlighted row in the open Share popover (`Enter` = once,
    /// `Shift+Enter` = allow in thread). Never revokes on `Enter`; `Delete` /
    /// `Backspace` handles revocation explicitly.
    pub(super) fn activate_share_menu_row(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.picker_open {
            return false;
        }
        let snap = self.model.read(cx).agent.render_snapshot();
        match snap.share_menu {
            Some(ShareMenuKind::Clipboard) => {
                let mode = if self.share_menu_row.min(1) == 0 {
                    ClipboardShareMode::Once
                } else {
                    ClipboardShareMode::Allowance
                };
                self.action(ThreadAction::PickClipboardShare(mode), window, cx);
                true
            }
            Some(ShareMenuKind::Visual) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1))) {
                    self.action(
                        ThreadAction::PickVisualShare {
                            target: target.clone(),
                            scope: if allow { ShareScope::Allowance } else { ShareScope::Once },
                        },
                        window,
                        cx,
                    );
                }
                true
            }
            Some(ShareMenuKind::Use) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1))) {
                    self.action(
                        ThreadAction::PickUseShare {
                            target: target.clone(),
                            scope: if allow { ShareScope::Allowance } else { ShareScope::Once },
                        },
                        window,
                        cx,
                    );
                }
                true
            }
            None => false,
        }
    }

    /// Revokes the highlighted Share in the open Share popover (`Delete` / `Backspace`).
    pub(super) fn revoke_share_menu_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.picker_open {
            return false;
        }
        let snap = self.model.read(cx).agent.render_snapshot();
        match snap.share_menu {
            Some(ShareMenuKind::Clipboard) if snap.clipboard_share != ClipboardShareMode::Off => {
                self.action(ThreadAction::ClearClipboardShare, window, cx);
                true
            }
            Some(ShareMenuKind::Visual) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1))) {
                    if snap.visual_allowances.contains(target) {
                        self.action(ThreadAction::RevokeVisualAllowance(target.clone()), window, cx);
                        return true;
                    }
                    if matches!(&snap.visual_share, VisualShareMode::Once(t) if t == target) {
                        self.action(ThreadAction::ClearVisualShare, window, cx);
                        return true;
                    }
                }
                false
            }
            Some(ShareMenuKind::Use) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1)))
                    && (snap.use_allowances.contains(target)
                        || snap.live_turn_uses.contains(target)
                        || snap.staged_once_use.as_ref() == Some(target))
                {
                    self.action(ThreadAction::RevokeUseShare(target.clone()), window, cx);
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}
