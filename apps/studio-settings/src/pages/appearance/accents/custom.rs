// SPDX-License-Identifier: MIT

use super::{AppearanceState, CUSTOM, Controls, Palette, Settings, Tools, swatches};
use crowbar_theme::{
    personalization::{Accent, Accents},
    store::DesignKey,
};
use crowbar_ui::{AccentGuide, ColorPick, ColorPicker, TextInput, TextInputEvent};
use gpui::{Context, Div, Entity, FocusHandle, Focusable, Subscription, Window, div, prelude::*, rgb};

struct Session {
    original: Option<Accent>,
    color: Accent,
    valid: bool,
    syncing_field: bool,
    before_drag: Option<(Accent, String)>,
}

impl Session {
    fn ready(&self) -> bool {
        self.valid && self.before_drag.is_none()
    }

    fn restore(&self, state: &mut AppearanceState) {
        if self.original != state.accents(state.chosen_design()).adjustment {
            state.set_theme_accent(self.original);
            state.mark_changed();
            state.log_preview();
        }
    }
}

pub(super) struct Custom {
    picker: ColorPicker,
    input: Entity<TextInput>,
    field: FocusHandle,
    done: FocusHandle,
    session: Option<Session>,
    observed: Option<(DesignKey, Accents)>,
    _subscription: Subscription,
}

fn nonpreset(value: &Accent) -> bool {
    !swatches().any(|(_, swatch)| swatch == Some(*value))
}

fn stored_custom(accents: Accents) -> Option<Accent> {
    [accents.adjustment, accents.locked]
        .into_iter()
        .flatten()
        .find(nonpreset)
}

fn picked_color(state: &AppearanceState) -> Option<Accent> {
    let accents = state.accents(state.chosen_design());
    stored_custom(accents)
        .or(accents.adjustment)
        .or_else(|| state.accent().map(|accent| accent.choice))
}

impl Custom {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let input = cx.new(|cx| {
            let mut field = TextInput::new("#49d7e8", 32, cx).with_aria_label("Custom accent hex");
            field.set_monospace(true);
            field
        });
        let subscription = cx.subscribe_in(&input, window, |this, field, event, w, cx| {
            let page = &mut this.pages.appearance;
            let controls = &mut page.inspector.accents;
            let Some(session) = &mut controls.custom.session else {
                return;
            };
            if page.state.in_flight() || page.state.load_error {
                return;
            }
            match event {
                TextInputEvent::Changed => {
                    let parsed = field.read(cx).text().parse::<Accent>();
                    session.valid = parsed.is_ok();
                    if std::mem::take(&mut session.syncing_field) {
                        cx.notify();
                        return;
                    }
                    this.close_guard.keep_editing();
                    match parsed {
                        Ok(value) => controls.custom.commit(value, &mut page.state),
                        Err(_) => {
                            session.restore(&mut page.state);
                            if let Some(color) = picked_color(&page.state) {
                                session.color = color;
                            }
                            controls.custom.observe_local_edit(&page.state);
                        }
                    }
                    cx.notify();
                }
                TextInputEvent::Submit => Self::finish(this, w, cx),
                TextInputEvent::Cancel if this.close_guard.confirming_close => this.dismiss_close_confirmation(w, cx),
                TextInputEvent::Cancel => {
                    controls.cancel(&mut page.state, w, cx);
                }
            }
        });
        Self {
            picker: ColorPicker::new(cx),
            field: input.read(cx).focus_handle(cx),
            input,
            done: super::tab_focus(cx),
            session: None,
            observed: None,
            _subscription: subscription,
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.field.is_focused(window) || self.done.is_focused(window) || self.picker.focused(window)
    }

    fn observe(state: &AppearanceState) -> Option<(DesignKey, Accents)> {
        Some((state.chosen_key()?, state.accents(state.chosen_design())))
    }

    pub(super) fn observe_local_edit(&mut self, state: &AppearanceState) {
        self.observed = Self::observe(state);
    }

    pub(super) fn open(&mut self, state: &AppearanceState, cx: &mut Context<Settings>) {
        if self.session.is_some() {
            return;
        }
        let Some(color) = picked_color(state) else { return };
        self.session = Some(Session {
            original: state.accents(state.chosen_design()).adjustment,
            color,
            valid: true,
            syncing_field: true,
            before_drag: None,
        });
        self.input
            .update(cx, |field, cx| field.set_text_selected(color.to_string(), 0..7, cx));
    }

    pub(super) fn swatch(&self, accents: Accents) -> Option<Accent> {
        self.session
            .as_ref()
            .map(|s| s.color)
            .or_else(|| accents.adjustment.or(accents.locked).filter(nonpreset))
    }

    pub(super) fn expanded(&self) -> bool {
        self.session.is_some()
    }

    pub(super) fn close(&mut self, state: &mut AppearanceState) {
        self.picker.cancel_drag();
        self.session = None;
        state.accent_preview = None;
        self.observe_local_edit(state);
    }

    fn finish(this: &mut Settings, w: &mut Window, cx: &mut Context<Settings>) {
        this.close_guard.keep_editing();
        let page = &mut this.pages.appearance;
        let controls = &mut page.inspector.accents;
        if controls.can_save() {
            controls.custom.close(&mut page.state);
            w.focus(&controls.choices[CUSTOM], cx);
        } else {
            w.focus(&controls.custom.field, cx);
        }
        cx.notify();
    }

    fn commit(&mut self, value: Accent, state: &mut AppearanceState) {
        let Some(session) = &mut self.session else { return };
        session.before_drag = None;
        session.color = value;
        state.accent_preview = None;
        if state.accents(state.chosen_design()).adjustment != Some(value) {
            state.set_theme_accent(Some(value));
            state.mark_changed();
            state.log_preview();
            self.observe_local_edit(state);
        }
    }

    fn pick(this: &mut Settings, event: &ColorPick, _: &mut Window, cx: &mut Context<Settings>) {
        let page = &mut this.pages.appearance;
        let state = &mut page.state;
        let custom = &mut page.inspector.accents.custom;
        let Some(session) = &mut custom.session else { return };
        if state.in_flight() || state.load_error {
            return;
        }
        this.close_guard.keep_editing();
        let value = match *event {
            ColorPick::Preview(rgb) => {
                session
                    .before_drag
                    .get_or_insert_with(|| (session.color, custom.input.read(cx).text().to_owned()));
                session.color = Accent::from_color(rgb);
                state.accent_preview = state.chosen_key().map(|key| (key, session.color));
                session.color.to_string()
            }
            ColorPick::Commit { rgb, .. } => {
                let color = Accent::from_color(rgb);
                custom.commit(color, state);
                color.to_string()
            }
            ColorPick::Cancel => {
                custom.revert_drag(state, cx);
                return;
            }
        };
        custom.sync_field(value, cx);
        cx.notify();
    }

    fn sync_field(&mut self, value: String, cx: &mut Context<Settings>) {
        let Some(session) = &mut self.session else { return };
        session.syncing_field = true;
        self.input.update(cx, |field, cx| field.set_text(value, cx));
    }

    fn revert_drag(&mut self, state: &mut AppearanceState, cx: &mut Context<Settings>) {
        state.accent_preview = None;
        if let Some(session) = &mut self.session
            && let Some((color, text)) = session.before_drag.take()
        {
            session.color = color;
            self.sync_field(text, cx);
        }
        cx.notify();
    }

    pub(super) fn panel(&self, state: &AppearanceState, codes: String, tools: &Tools<'_, '_>) -> Div {
        let Some(session) = &self.session else { return div() };
        let Tools { palette: p, window, cx } = *tools;
        let colors = state
            .chosen_design()
            .map(|d| &d.colors)
            .or_else(|| state.latest_revision().map(|r| r.choice().colors()));
        let valid = session.valid;
        let entry = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .child(
                tools
                    .link("custom-accent-done", &self.done, "Done", session.ready(), Self::finish)
                    .px_1(),
            );
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(crate::scroll::target(entry, self.field.is_focused(window)))
            .child(
                div()
                    .id("custom-accent-feedback")
                    .text_color(rgb(if valid { p.muted } else { p.danger }))
                    .text_size(p.interface.px(12.))
                    .when(valid, |d| d.child(codes))
                    .when(!valid, |d| {
                        d.role(gpui::Role::Status)
                            .aria_label("Use six hex digits, like #49d7e8.")
                            .child("Use six hex digits.")
                    }),
            )
            .when_some(colors.filter(|_| !state.displayed().studio), |d, colors| {
                d.child(self.picker.expanded(
                    session.color.rgb(),
                    Some(AccentGuide::Personal(colors)),
                    p,
                    window,
                    cx.listener(Self::pick),
                ))
            })
    }
}

impl Controls {
    pub(in crate::pages::appearance) fn can_save(&self) -> bool {
        self.custom.session.as_ref().is_none_or(Session::ready)
    }

    pub(in crate::pages::appearance) fn clear(&mut self, state: &mut AppearanceState) {
        self.custom.close(state);
        self.custom.observed = None;
    }

    pub(in crate::pages::appearance) fn prepare(
        &mut self,
        state: &mut AppearanceState,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        if state.in_flight() || state.load_error {
            self.clear(state);
        } else if self.custom.observed != Custom::observe(state) {
            self.custom.close(state);
            if stored_custom(state.accents(state.chosen_design())).is_some() {
                self.custom.open(state, cx);
            }
        }
        let studio = state.displayed().studio;
        if studio {
            self.cancel_drag(state, cx);
        }
        if (!self.custom.expanded() && self.custom.focused(window)) || (studio && self.custom.picker.focused(window)) {
            window.focus(&self.choices[CUSTOM], cx);
        }
        if self.custom.expanded() {
            self.custom.input.update(cx, |field, _| field.set_palette(p));
        }
    }

    pub(in crate::pages::appearance) fn cancel_drag(
        &mut self,
        state: &mut AppearanceState,
        cx: &mut Context<Settings>,
    ) -> bool {
        if !self.custom.picker.cancel_drag() {
            return false;
        }
        self.custom.revert_drag(state, cx);
        true
    }

    pub(in crate::pages::appearance) fn cancel(
        &mut self,
        state: &mut AppearanceState,
        w: &mut Window,
        cx: &mut Context<Settings>,
    ) -> bool {
        if self.cancel_drag(state, cx) {
            return true;
        }
        let Some(session) = self.custom.session.take() else {
            return false;
        };
        session.restore(state);
        self.custom.close(state);
        w.focus(&self.choices[CUSTOM], cx);
        cx.notify();
        true
    }
}
