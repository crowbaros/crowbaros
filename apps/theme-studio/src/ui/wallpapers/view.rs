// SPDX-License-Identifier: MIT

use super::{Action, Command, Control, Generator, Session, Studio, Workspace, step};
use crate::ui::{ControlSpec, toggled};
use crowbar_ui::{ButtonLabel, FocusPool, Icon, UiPalette, bind_activate, compact, scroll};
use gpui::{prelude::*, *};
use gpui_component::{input::InputState, tooltip::Tooltip};

struct Layout {
    split: bool,
    gallery: bool,
    short: bool,
    art: f32,
    panel: f32,
}

impl Layout {
    fn new(w: &Window, p: UiPalette) -> Self {
        let size = w.viewport_size();
        let width = f32::from(size.width);
        let height = f32::from(size.height);
        let short = height < 260.;
        let split = width >= 660. && height >= 344.;
        let panel = if split {
            (width * 0.24).clamp(230., 288.)
        } else {
            (width - 16.).clamp(1., 460.)
        };
        let available = (width - panel - 72.).min(960.);
        let limit = p.text_size().grow(642.);
        let gallery = split && available.min((height - 195.) * 16. / 9.) >= limit;
        let art = if split {
            let space = height - if gallery { 195. } else { 128. };
            available.min(space * 16. / 9.)
        } else {
            let space = if short {
                (height - 88.).min(height * 0.34)
            } else {
                (height - 168.).min(height * 0.4)
            };
            (width - if short { 130. } else { 16. })
                .min(space * 16. / 9.)
                .clamp(1., 620.)
        };
        Self {
            split,
            gallery,
            short,
            art: art.floor(),
            panel: panel.floor(),
        }
    }
}

struct View<'a> {
    session: &'a Session,
    seed: &'a Entity<InputState>,
    controls: &'a mut FocusPool<Control>,
    palette: UiPalette,
    layout: Layout,
    can_add: bool,
    ready: bool,
    valid: bool,
    rendering: bool,
}

impl Workspace {
    pub(in crate::ui) fn view(
        &self,
        controls: &mut FocusPool<Control>,
        palette: UiPalette,
        focus: &FocusHandle,
        browsing: bool,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Option<(Div, Div)> {
        let session = self.session.as_ref()?;
        let mut view = View {
            session,
            seed: &self.seed,
            controls,
            palette,
            layout: Layout::new(w, palette),
            can_add: session.can_add,
            ready: self.ready(cx).is_some(),
            valid: self.requested(cx).is_some(),
            rendering: self.running.is_some(),
        };
        let toolbar = view.toolbar(w, cx);
        let hero = view.hero(w, cx);
        let settings = view.settings(focus, browsing, w, cx);
        let split = view.layout.split;
        let content = div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .when(split, |d| d.justify_center().gap(px(24.)).px(px(16.)).py(px(12.)))
            .when(!split, |d| d.flex_col().gap(px(4.)).pt(px(4.)))
            .child(hero)
            .child(settings);
        Some((toolbar, content))
    }
}

impl View<'_> {
    fn button(
        &mut self,
        command: Command,
        label: impl Into<ButtonLabel>,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        let enabled = match command {
            Command::Use => self.ready,
            Command::Another => self.ready && self.can_add,
            _ => true,
        };
        ControlSpec::new(
            format!("art-{command:?}"),
            command.control(),
            label,
            Action::Artwork(command),
        )
        .enabled(enabled)
        .primary(command == Command::Use)
        .draw(self.controls, self.palette, command == Command::Palette, w, cx)
        .px(px(8.))
        .h(px(30.))
    }

    fn toolbar(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let width = w.viewport_size().width;
        let compact = width < px(720.);
        let back = if compact {
            ButtonLabel::icon(Icon::ArrowLeft, "Back to draft")
        } else {
            ButtonLabel::leading(Icon::ArrowLeft, "Back to draft")
        };
        let mut bar = div().flex().items_center().gap(px(4.)).child(
            self.button(Command::Back, back, w, cx)
                .when(compact, |b| b.w(px(28.)).px_0())
                .tooltip(|w, cx| Tooltip::new("Discard preview and return to draft · Esc").build(w, cx)),
        );
        let update = self.session.replace.is_some();
        if update && self.can_add {
            let label = if compact {
                ButtonLabel::icon(Icon::Copy, "Add as new")
            } else {
                "Add as new".into()
            };
            bar = bar.child(
                self.button(Command::Another, label, w, cx)
                    .when(compact, |b| b.w(px(28.)).px_0())
                    .tooltip(|w, cx| Tooltip::new("Add as new and keep the original").build(w, cx)),
            );
        }
        let (name, brief) = if update {
            ("Update wallpaper", "Update")
        } else {
            ("Add wallpaper", "Add")
        };
        bar.child(
            self.button(Command::Use, if compact { brief } else { name }, w, cx)
                .aria_label(name)
                .aria_keyshortcuts("Control+Enter")
                .when(width < px(340.), |d| d.px(px(4.)))
                .tooltip(move |w, cx| Tooltip::new(format!("{name} · Ctrl+Enter")).build(w, cx)),
        )
    }

    fn hero(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let p = self.palette;
        let width = self.layout.art;
        let frame = self.session.frame.as_ref();
        let radius = px(if self.layout.short { 5. } else { 12. });
        let image = div()
            .id("generated-art")
            .w(px(width))
            .h(px(width * 9. / 16.))
            .flex_none()
            .bg(rgb(p.surface))
            .rounded(radius)
            .overflow_hidden()
            .when_some(frame, |d, frame| {
                let s = frame.study.recipe().settings;
                d.role(Role::Image)
                    .aria_label(format!("{} wallpaper · seed {}", s.generator.label(), s.seed))
                    .aria_description(format!(
                        "{} composition, {} contrast, {} complexity.",
                        s.composition.label(),
                        s.contrast.label(),
                        s.complexity.label()
                    ))
                    .child(
                        img(frame.hero.clone())
                            .size_full()
                            .rounded(radius)
                            .object_fit(ObjectFit::Contain),
                    )
            });
        let mut body = div()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(image);
        if self.layout.gallery {
            body = body.child(self.gallery(w, cx));
        } else if self.layout.short {
            return div()
                .flex_none()
                .flex()
                .gap(px(8.))
                .items_center()
                .child(body)
                .child(self.status(true));
        } else {
            body = body.child(
                div()
                    .w(px(width))
                    .h(p.grow(36.))
                    .text_center()
                    .line_height(p.interface.line(18.))
                    .child(self.status(false)),
            );
        }
        body
    }

    fn gallery(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let p = self.palette;
        let mut gallery = div().w(px(self.layout.art)).flex().gap(px(4.));
        for (i, style) in Generator::ALL.into_iter().enumerate() {
            let command = Command::Style(style);
            let active = self.session.style() == command;
            let focus = self.controls.handle(command.control(), cx).tab_stop(active);
            let preview = self.session.frame.as_ref().and_then(|f| f.styles.get(i));
            let tile = div()
                .id(("generated-style", i))
                .role(Role::Button)
                .aria_label(style.label())
                .aria_toggled(toggled(active))
                .aria_description("Use the arrow keys to move between styles.")
                .track_focus(&focus)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .p(px(4.))
                .rounded(px(9.))
                .cursor_pointer()
                .border_2()
                .border_color(transparent_black())
                .when(active, |d| d.bg(rgb(p.surface_elevated)))
                .when(focus.is_focused(w), |d| d.border_dashed().border_color(rgb(p.focus)))
                .hover(move |s| s.bg(rgb(p.surface_elevated)).underline())
                .child(
                    div()
                        .w_full()
                        .h(px((self.layout.art - 108.) / 7. * 9. / 16.))
                        .relative()
                        .rounded(px(5.))
                        .overflow_hidden()
                        .when_some(preview, |d, preview| {
                            d.child(
                                img(preview.clone())
                                    .size_full()
                                    .rounded(px(5.))
                                    .object_fit(ObjectFit::Cover),
                            )
                        })
                        .when(active, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .bottom(px(2.))
                                    .right(px(2.))
                                    .p(px(2.))
                                    .bg(rgb(p.surface))
                                    .rounded_full()
                                    .child(p.icon(Icon::Check, compact::signal(p), 14.)),
                            )
                        }),
                )
                .text_size(p.interface.px(12.))
                .whitespace_nowrap()
                .when(active, |d| d.font_weight(p.interface.emphasis()))
                .child(style.label());
            let target = cx.weak_entity();
            gallery = gallery.child(bind_activate(tile, true, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Artwork(command), w, cx));
            }));
        }
        gallery
    }
    fn status(&self, brief: bool) -> Stateful<Div> {
        let p = self.palette;
        let settings = self.session.working.settings;
        let style = settings.generator.label();
        let (message, short, ink) = if !self.valid {
            ("Enter a seed from 0 to 4294967295.", "Seed 0 to\n4294967295", p.danger)
        } else if let Some(error) = &self.session.failure {
            let compact = if error.contains("already") {
                "Already in\ndraft"
            } else {
                "Try another\nsetting"
            };
            (error.as_str(), compact, p.danger)
        } else if self.rendering {
            ("Drawing wallpaper…", "Drawing…", p.muted)
        } else if !self.ready {
            ("Change a setting to update this wallpaper.", "Unchanged", p.muted)
        } else {
            ("A new seed changes the layout.", style, p.muted)
        };
        let summary = brief && self.ready && self.session.failure.is_none() && !self.rendering;
        let name = if summary {
            format!("{style} · {message}")
        } else {
            message.to_owned()
        };
        div()
            .id("art-status")
            .role(Role::Status)
            .aria_label(name.clone())
            .text_color(rgb(ink))
            .text_size(p.interface.px(if brief { 11. } else { 12. }))
            .when(brief, |d| {
                d.w(px(108.))
                    .line_height(p.interface.line(15.))
                    .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
            })
            .child(if brief { short } else { message }.to_owned())
            .when(summary, |d| {
                d.child(
                    div().flex().mt(px(4.)).gap(px(3.)).children(
                        self.session
                            .working
                            .swatches()
                            .into_iter()
                            .map(|ink| compact::color_sample(p, ink).size(px(12.)).rounded_full()),
                    ),
                )
            })
    }

    fn choice(
        &mut self,
        command: Command,
        name: &'static str,
        value: &'static str,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let handle = self.controls.handle(command.control(), cx);
        let focused = handle.is_focused(w);
        let action = match command {
            Command::Style(g) => Command::Style(step(&Generator::ALL, g, true)),
            _ => command,
        };
        let row = div()
            .id(format!("wallpaper-{name}"))
            .role(Role::Button)
            .aria_label(name)
            .aria_value(value)
            .aria_description("Use the arrow keys to change the value.")
            .track_focus(&handle)
            .cursor_pointer()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(if self.layout.short { 34. } else { 38. }))
            .px(px(4.))
            .rounded(px(7.))
            .border_2()
            .border_color(transparent_black())
            .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
            .hover(move |s| s.bg(rgb(p.surface_elevated)))
            .text_size(p.interface.px(if self.layout.panel < 224. { 12. } else { 13. }))
            .child(div().flex_1().child(name))
            .child(div().font_weight(p.interface.emphasis()).child(value))
            .child(p.icon(Icon::ChevronRight, p.muted, 14.).flex_none());
        let target = cx.weak_entity();
        bind_activate(scroll::target(row, focused), true, move |w, cx| {
            let _ = target.update(cx, |s, cx| s.execute(Action::Artwork(action), w, cx));
        })
    }

    fn seed_row(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let p = self.palette;
        let focused = self.seed.read(cx).focus_handle(cx).is_focused(w)
            || self
                .controls
                .get(&Command::NextSeed.control())
                .is_some_and(|h| h.is_focused(w));
        let tight = self.layout.panel < 224.;
        let input = crowbar_ui::component_input(self.seed, w, cx)
            .px(px(8.))
            .when(tight, |d| d.px(px(4.)));
        let row = div()
            .flex()
            .flex_none()
            .w_full()
            .items_center()
            .gap(px(if tight { 2. } else { 4. }))
            .child(
                div()
                    .when(!tight, |d| d.px(px(4.)))
                    .text_size(p.interface.px(12.))
                    .child("Seed"),
            )
            .child(div().flex_1().min_w_0().child(input))
            .child(
                self.button(Command::NextSeed, ButtonLabel::icon(Icon::Refresh, "Next seed"), w, cx)
                    .px_0()
                    .w(px(if tight { 28. } else { 30. }))
                    .tooltip(|w, cx| Tooltip::new("Next seed").build(w, cx)),
            );
        scroll::target(row, focused)
    }

    fn settings(&mut self, focus: &FocusHandle, browsing: bool, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
        let p = self.palette;
        let settings = self.session.working.settings;
        let mut fields = div()
            .w_full()
            .min_h_full()
            .flex()
            .flex_col()
            .gap(px(if self.layout.short { 3. } else { 8. }))
            .when(self.layout.split, Styled::justify_center);
        if self.layout.gallery {
            fields = fields.child(
                div()
                    .px(px(4.))
                    .mb(px(8.))
                    .font_weight(p.interface.emphasis())
                    .text_size(p.interface.px(22.))
                    .child(settings.generator.label()),
            );
        } else {
            fields = fields.child(self.choice(self.session.style(), "Style", settings.generator.label(), w, cx));
        }
        fields = fields.child(self.seed_row(w, cx));
        for (command, name, value) in [
            (Command::Composition, "Composition", settings.composition.label()),
            (Command::Contrast, "Contrast", settings.contrast.label()),
            (Command::Complexity, "Complexity", settings.complexity.label()),
        ] {
            fields = fields.child(self.choice(command, name, value, w, cx));
        }
        let current = self.session.uses_palette();
        let source = if current { "Draft colors" } else { "Saved colors" };
        let inks = self.session.working.swatches();
        fields = fields.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .px(px(4.))
                .h(px(28.))
                .child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(source),
                )
                .child(
                    div()
                        .id("art-inks")
                        .role(Role::Image)
                        .aria_label(format!("{source} · {}", inks.map(crowbar_theme::hex).join(", ")))
                        .flex()
                        .gap(px(3.))
                        .children(inks.into_iter().map(|ink| {
                            compact::color_sample(p, ink)
                                .size(px(if self.layout.panel < 224. { 12. } else { 16. }))
                                .rounded_full()
                        })),
                ),
        );
        if self.session.original != self.session.palette {
            fields = fields.child(
                self.button(
                    Command::Palette,
                    if current {
                        "Use saved colors"
                    } else {
                        "Use draft colors"
                    },
                    w,
                    cx,
                )
                .tooltip(|w, cx| Tooltip::new("Keep this layout and switch the palette").build(w, cx)),
            );
        }
        if self.layout.gallery {
            fields = fields.child(div().px(px(4.)).h(px(48.)).flex_none().child(self.status(false)));
        }
        scroll::follow(div().child(fields), &self.session.scroll, !browsing, Some(focus))
            .id("art-controls")
            .w(px(self.layout.panel))
            .min_h_0()
            .when(self.layout.split, Styled::h_full)
            .when(!self.layout.split, Styled::flex_1)
            .overflow_y_scroll()
            .track_scroll(&self.session.scroll)
            .on_scroll(cx.listener(|s, _, _, _| s.browsing = true))
    }
}
