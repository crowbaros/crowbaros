// SPDX-License-Identifier: MIT
mod dropper;
mod preview;
mod view;
use dropper::Picker;

use super::{Action, Appearance, ControlSpec, Draft, Studio, StudioControl as Control, Study};
use crowbar_actions::appearance::drafts::ColorChange;
use crowbar_theme::{
    color::Rgb,
    editing::{ColorFormat, ColorPlan, Group, Link, Role as Ink, Swatch, Vision},
};
use crowbar_ui::{ButtonLabel, ColorPick, ColorPicker, FocusPool, UiPalette, scroll};
use gpui::{App, AppContext, Context, Entity, KeyDownEvent, ScrollHandle, Subscription, Window, px};
use gpui::{Div, FocusHandle, RenderImage, Stateful, Styled};
use gpui_component::input::{InputEvent, InputState};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Open,
    Custom,
    Back,
    Browse,
    Select(Ink),
    Format(ColorFormat),
    Set,
    Pick,
    UseSample,
    Vision,
    Correct,
    Accept,
    Tone(usize),
    Lock,
    Relink,
    Undo,
    Redo,
    Companion,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Closed,
    Edit,
    Roles,
    Sample(Picker),
    Correction,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Snapshot {
    plan: ColorPlan,
    variant: Appearance,
    study: Study,
    accent: Rgb,
}

impl From<&Draft> for Snapshot {
    fn from(draft: &Draft) -> Self {
        Self {
            plan: draft.plan.clone(),
            variant: draft.variant,
            study: draft.study,
            accent: draft.accent,
        }
    }
}

impl Snapshot {
    fn restore(self, draft: &mut Draft) {
        draft.plan = self.plan;
        draft.variant = self.variant;
        draft.study = self.study;
        draft.accent = self.accent;
    }
}

#[derive(Clone, Default)]
struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

struct StartingAccent {
    original: Rgb,
    preview: Option<Rgb>,
    history: History,
}

#[derive(Default)]
struct Session {
    page: Page,
    history: History,
    starting: Option<StartingAccent>,
    before_pick: Option<String>,
    held_edit: bool,
    roles: ScrollHandle,
    body: ScrollHandle,
    mapped: bool,
    browsing: bool,
    vision: Vision,
}

pub(super) struct Workspace {
    pub(super) picker: ColorPicker,
    session: Session,
    role: Ink,
    format: ColorFormat,
    field: Entity<InputState>,
    original: String,
    _subscription: Subscription,
}

impl Workspace {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let field = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Color value")
                .validate(|text, _| text.len() <= 96)
        });
        let subscription = cx.subscribe_in(&field, w, |s, _, event, w, cx| match event {
            InputEvent::Change => {
                if s.colors.pending(cx) {
                    s.colors.session.mapped = false;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => s.execute(Action::Color(Command::Set), w, cx),
            _ => (),
        });
        Self {
            picker: ColorPicker::new(cx),
            session: Session::default(),
            role: Ink::Accent,
            format: ColorFormat::Hex,
            field,
            original: String::new(),
            _subscription: subscription,
        }
    }

    pub(super) fn open(&self) -> bool {
        self.session.page != Page::Closed
    }

    pub(super) fn customizing(&self) -> bool {
        self.session.starting.is_some()
    }

    pub(super) fn starting_preview(&self) -> Option<Rgb> {
        self.session.starting.as_ref()?.preview
    }

    pub(super) fn finish_starting(&mut self) {
        self.session.starting = None;
    }

    pub(super) fn reset(&mut self) {
        self.picker.cancel_drag();
        self.session = Session::default();
        self.role = Ink::Accent;
        self.format = ColorFormat::Hex;
    }

    fn wide(w: &Window) -> bool {
        w.viewport_size().width >= px(680.)
    }

    fn sampling(&self) -> bool {
        matches!(self.session.page, Page::Sample(_))
    }

    fn correcting(&self) -> bool {
        self.session.page == Page::Correction
    }

    pub(super) fn preview(&self, draft: &Draft, cx: &App) -> Draft {
        let mut preview = draft.clone();
        if self.correcting() {
            if let Some(proposal) = draft.correction() {
                preview.plan = proposal;
            }
        } else if self.pending(cx)
            && let Ok(swatch) = self.input(cx)
        {
            let _ = preview.change_color(ColorChange::Set {
                role: self.role,
                value: Rgb::from_color(swatch.rgb),
            });
        }
        preview
    }

    fn role_list(&self, w: &Window) -> bool {
        self.session.page == Page::Roles && !Self::wide(w)
    }

    pub(super) fn pending(&self, cx: &App) -> bool {
        self.open() && self.original != self.field.read(cx).value().as_str()
    }

    fn enabled(&self, command: Command, cx: &App) -> bool {
        match command {
            Command::Undo => !self.session.history.undo.is_empty() || self.pending(cx),
            Command::Redo => !self.session.history.redo.is_empty() && !self.pending(cx),
            Command::Set => self.pending(cx),
            Command::Correct => !self.pending(cx),
            _ => true,
        }
    }

    fn input(&self, cx: &App) -> Result<Swatch, &'static str> {
        self.format.parse(self.field.read(cx).value().as_str())
    }

    pub(super) fn record(&mut self, before: Snapshot) {
        self.session.held_edit = false;
        let session = &mut self.session.history;
        if session.undo.len() == 128 {
            session.undo.remove(0);
        }
        session.undo.push(before);
        session.redo.clear();
    }

    fn history(&mut self, command: Command, draft: &mut Draft) -> bool {
        let History { undo, redo } = &mut self.session.history;
        let (from, to) = if command == Command::Undo {
            (undo, redo)
        } else {
            (redo, undo)
        };
        let Some(previous) = from.pop() else { return false };
        to.push(Snapshot::from(&*draft));
        previous.restore(draft);
        true
    }

    fn sync(&mut self, draft: &Draft, w: &mut Window, cx: &mut Context<Studio>) {
        self.session.mapped = false;
        self.original = self.format.format(self.role.rgb(&draft.colors()));
        self.field
            .update(cx, |field, cx| field.set_value(self.original.clone(), w, cx));
    }

    fn focus(&self, w: &mut Window, cx: &mut Context<Studio>) {
        self.field.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    fn locked(&self, draft: &Draft) -> bool {
        draft.plan.link(draft.variant, self.role) == Link::Locked
    }
}

pub(super) struct Editor<'a> {
    pub(super) draft: &'a mut Draft,
    pub(super) colors: &'a mut Workspace,
    pub(super) palette: UiPalette,
    pub(super) samples: super::Samples,
    pub(super) previews: &'a [Arc<RenderImage>],
    pub(super) controls: &'a mut FocusPool<Control>,
    pub(super) focus: &'a FocusHandle,
    pub(super) changed: bool,
}

impl Editor<'_> {
    fn color_button(
        &mut self,
        command: Command,
        label: impl Into<ButtonLabel>,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        let enabled = self.colors.enabled(command, cx);
        ControlSpec::new(
            format!("color-{command:?}"),
            Control::Color(command),
            label,
            Action::Color(command),
        )
        .enabled(enabled)
        .primary(matches!(command, Command::Set | Command::Accept) && enabled)
        .draw(
            self.controls,
            self.palette,
            !matches!(command, Command::Back | Command::Accept | Command::Undo | Command::Redo),
            w,
            cx,
        )
        .h(px(30.))
        .px(px(8.))
    }

    fn color_focus(&mut self, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
        self.controls.handle(Control::Color(command), cx).focus(w, cx);
    }

    pub(super) fn focus_color(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        self.colors.session.browsing = false;
        if self.colors.correcting() {
            self.color_focus(Command::Back, w, cx);
        } else if self.colors.sampling() {
            self.color_focus(Command::UseSample, w, cx);
        } else if self.colors.role_list(w) {
            self.color_focus(Command::Select(self.colors.role), w, cx);
        } else if self.colors.locked(self.draft) {
            self.color_focus(Command::Lock, w, cx);
        } else {
            self.colors.focus(w, cx);
        }
    }

    fn sync_color(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        self.colors.sync(self.draft, w, cx);
        self.focus_color(w, cx);
        cx.notify();
    }

    fn change_color(&mut self, change: ColorChange) {
        let draft = &mut *self.draft;
        let before = Snapshot::from(&*draft);
        if draft.change_color(change).is_ok() && before != Snapshot::from(&*draft) {
            self.colors.record(before);
            self.changed = true;
        }
    }

    fn accept_input(&mut self, w: &mut Window, cx: &mut Context<Studio>) -> bool {
        if !self.colors.pending(cx) {
            return true;
        }
        let Ok(value) = self.colors.input(cx) else {
            self.colors.focus(w, cx);
            cx.notify();
            return false;
        };
        self.change_color(ColorChange::Set {
            role: self.colors.role,
            value: Rgb::from_color(value.rgb),
        });
        self.sync_color(w, cx);
        self.colors.session.mapped = value.gamut_mapped;
        true
    }

    pub(super) fn finish_colors(&mut self, w: &mut Window, cx: &mut Context<Studio>) -> bool {
        if self.colors.sampling() || self.colors.correcting() || !self.accept_input(w, cx) {
            return false;
        }
        self.colors.session.page = Page::Closed;
        self.colors.session.vision = Vision::Standard;
        self.color_focus(Command::Open, w, cx);
        cx.notify();
        true
    }

    fn commit_pick(&mut self, rgb: u32, repeated: bool, w: &mut Window, cx: &mut Context<Studio>) {
        let continuing = repeated && self.colors.session.held_edit;
        let before = Snapshot::from(&*self.draft);
        let value = Rgb::from_color(rgb);
        let pointer = if let Some(start) = &mut self.colors.session.starting {
            self.draft.accent = value;
            start.preview.take().is_some()
        } else {
            let role = self.colors.role;
            if role.rgb(&self.draft.colors()) != rgb {
                let _ = self.draft.change_color(ColorChange::Set { role, value });
            }
            self.colors.sync(self.draft, w, cx);
            self.colors.session.before_pick.take().is_some()
        };
        self.changed = before != Snapshot::from(&*self.draft);
        if self.changed && !continuing {
            self.colors.record(before);
        }
        self.colors.session.held_edit = !pointer && (continuing || self.changed);
    }

    pub(super) fn pick(&mut self, event: ColorPick, w: &mut Window, cx: &mut Context<Studio>) {
        let colors = &mut self.colors;
        if !colors.customizing() && (!colors.open() || colors.locked(self.draft)) {
            return;
        }
        colors.session.browsing = false;
        match event {
            ColorPick::Commit { rgb, repeated } => self.commit_pick(rgb, repeated, w, cx),
            ColorPick::Preview(rgb) => {
                colors.session.held_edit = false;
                if let Some(start) = &mut colors.session.starting {
                    start.preview = Some(Rgb::from_color(rgb));
                } else {
                    colors
                        .session
                        .before_pick
                        .get_or_insert_with(|| colors.field.read(cx).value().to_string());
                    let value = colors.format.format(rgb);
                    colors.field.update(cx, |field, cx| field.set_value(value, w, cx));
                }
            }
            ColorPick::Cancel => {
                if let Some(start) = &mut colors.session.starting {
                    start.preview = None;
                } else if let Some(value) = colors.session.before_pick.take() {
                    colors.field.update(cx, |field, cx| field.set_value(value, w, cx));
                }
            }
        }
        cx.notify();
    }

    fn draft_command(&mut self, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
        match command {
            Command::Open => {
                self.colors.session.browsing = false;
                self.colors.session.page = Page::Edit;
                self.sync_color(w, cx);
                return;
            }
            Command::Custom if !self.colors.customizing() => {
                self.colors.session.starting = Some(StartingAccent {
                    original: self.draft.accent,
                    preview: None,
                    history: self.colors.session.history.clone(),
                });
                self.colors.picker.focus(w, cx);
                cx.notify();
                return;
            }
            Command::Custom => self.colors.finish_starting(),
            Command::Back => {
                let Some(start) = self.colors.session.starting.take() else {
                    return;
                };
                self.colors.session.history = start.history;
                self.changed = self.draft.accent != start.original;
                self.draft.accent = start.original;
            }
            Command::Undo | Command::Redo => {
                self.colors.finish_starting();
                self.changed = self.colors.history(command, self.draft);
            }
            _ => return,
        }
        self.color_focus(Command::Custom, w, cx);
        cx.notify();
    }

    pub(super) fn color_command(&mut self, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
        self.colors.session.held_edit = false;
        if !self.colors.open() {
            self.draft_command(command, w, cx);
            return;
        }
        let draft = &*self.draft;
        if !self.colors.enabled(command, cx) {
            return;
        }
        self.colors.session.browsing = false;
        self.colors.session.mapped = false;
        let role = self.colors.role;
        let locked = self.colors.locked(draft);
        if self.colors.correcting() {
            match command {
                Command::Back | Command::Open => (),
                Command::Accept => self.change_color(ColorChange::Correct {}),
                _ => return,
            }
            self.colors.session.page = Page::Edit;
            self.colors.session.body.set_offset(Default::default());
            self.sync_color(w, cx);
            return;
        }
        if let Page::Sample(picker) = self.colors.session.page {
            match command {
                Command::Back | Command::Open => (),
                Command::UseSample => {
                    let value = picker.value(draft, self.palette.canvas);
                    self.change_color(ColorChange::Set {
                        role,
                        value: Rgb::from_color(value),
                    });
                }
                _ => return,
            }
            self.colors.session.page = Page::Edit;
            self.sync_color(w, cx);
            return;
        }
        match command {
            Command::Vision => {
                let v = &mut self.colors.session.vision;
                let i = Vision::ALL.iter().position(|x| x == v).unwrap_or_default();
                *v = Vision::ALL[(i + 1) % Vision::ALL.len()];
                self.color_focus(command, w, cx);
                cx.notify();
                return;
            }
            Command::Correct => {
                if draft.correction().is_some() {
                    self.colors.session.page = Page::Correction;
                    self.colors.session.body.set_offset(Default::default());
                    self.focus_color(w, cx);
                    cx.notify();
                }
                return;
            }
            Command::Back | Command::Open => {
                if self.colors.pending(cx) || self.colors.role_list(w) {
                    self.colors.session.page = Page::Edit;
                    self.sync_color(w, cx);
                } else {
                    self.finish_colors(w, cx);
                }
                return;
            }
            Command::Undo | Command::Redo => {
                if !self.colors.pending(cx) && self.colors.history(command, self.draft) {
                    self.changed = true;
                }
                self.colors.session.page = Page::Edit;
                self.sync_color(w, cx);
                return;
            }
            Command::Set => {
                if self.accept_input(w, cx) {
                    self.focus_color(w, cx);
                }
                return;
            }
            _ => (),
        }
        if !self.accept_input(w, cx) {
            return;
        }
        self.colors.session.page = Page::Edit;
        match command {
            Command::Browse => {
                self.colors.session.page = Page::Roles;
                self.color_focus(Command::Select(role), w, cx);
                cx.notify();
                return;
            }
            Command::Pick if !locked => {
                self.colors.session.page = Page::Sample(Picker::new(self.draft));
                self.focus_color(w, cx);
                cx.notify();
                return;
            }
            Command::Select(next) => {
                self.colors.role = next;
                self.colors.session.body.set_offset(Default::default());
            }
            Command::Format(format) => self.colors.format = format,
            Command::Lock => self.change_color(if locked {
                ColorChange::Unlock { role }
            } else {
                ColorChange::Lock { role }
            }),
            Command::Relink => self.change_color(ColorChange::Relink { role }),
            Command::Companion => self.change_color(ColorChange::Companion {}),
            Command::Tone(index) if !locked => {
                if let Some(&rgb) = crowbar_theme::editing::ramp(role.rgb(&self.draft.colors())).get(index) {
                    self.change_color(ColorChange::Set {
                        role,
                        value: Rgb::from_color(rgb),
                    });
                }
            }
            _ => return,
        }
        self.sync_color(w, cx);
    }

    pub(super) fn color_layout(&mut self, w: &Window) {
        if matches!(self.colors.session.page, Page::Edit | Page::Roles)
            && let Some(h) = self.controls.get(&Control::Color(Command::Select(self.colors.role)))
        {
            if h.is_focused(w) {
                self.colors.session.page = Page::Roles;
            } else if Workspace::wide(w) {
                self.colors.session.page = Page::Edit;
            }
        }
    }

    fn current_tone(&self, w: &Window) -> Option<usize> {
        (0..9).find(|&i| {
            self.controls
                .get(&Control::Color(Command::Tone(i)))
                .is_some_and(|h| h.is_focused(w))
        })
    }

    pub(super) fn color_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
        self.colors.session.browsing = false;
        if self.colors.sampling() {
            return;
        }
        if self.colors.correcting() {
            if scroll::read(&self.colors.session.body, event) {
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if !event.keystroke.modifiers.modified()
            && let Some(index) = self.current_tone(w)
        {
            let next = match event.keystroke.key.as_str() {
                "left" => index.saturating_sub(1),
                "right" => (index + 1).min(8),
                "home" => 0,
                "end" => 8,
                _ => return,
            };
            self.color_focus(Command::Tone(next), w, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let handle = self.controls.get(&Control::Color(Command::Select(self.colors.role)));
        let on_role = handle.is_some_and(|h| h.is_focused(w));
        let list = self.colors.role_list(w);
        if on_role && !event.keystroke.modifiers.modified() {
            let roles = Group::ALL.into_iter().flat_map(Group::roles).collect::<Vec<_>>();
            let index = roles.iter().position(|&r| r == self.colors.role).unwrap_or_default();
            let group = self.colors.role.group();
            let next = match event.keystroke.key.as_str() {
                "down" => roles[(index + 1).min(roles.len() - 1)],
                "up" => roles[index.saturating_sub(1)],
                "home" => roles[0],
                "end" => roles[roles.len() - 1],
                "left" | "right" => {
                    let offset = if event.keystroke.key == "right" {
                        1
                    } else {
                        Group::ALL.len() - 1
                    };
                    let start = Group::ALL.iter().position(|&g| g == group).unwrap_or_default();
                    Group::ALL[(start + offset) % Group::ALL.len()]
                        .roles()
                        .next()
                        .unwrap_or(self.colors.role)
                }
                _ => return,
            };
            cx.stop_propagation();
            if !self.accept_input(w, cx) {
                return;
            }
            self.colors.session.page = Page::Roles;
            self.colors.role = next;
            self.colors.session.body.set_offset(Default::default());
            self.colors.sync(self.draft, w, cx);
            self.color_focus(Command::Select(next), w, cx);
            cx.notify();
        } else if scroll::page(
            if list || on_role {
                &self.colors.session.roles
            } else {
                &self.colors.session.body
            },
            event,
        ) {
            self.colors.session.browsing = true;
            cx.stop_propagation();
            cx.notify();
        }
    }
}
