// SPDX-License-Identifier: MIT

use super::{Action, Appearance, Command, Comparison, Control, Design, Side, Studio};
use crate::ui::{ControlSpec, Samples, review, toggled};
use crowbar_theme::{accessibility::DisplayColors, hex, review::SCENES};
use crowbar_ui::{ButtonLabel, FocusPool, Icon, UiPalette, bind_activate, compact, scroll};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

impl Comparison {
    pub(in crate::ui) fn view(
        &self,
        controls: &mut FocusPool<Control>,
        palette: UiPalette,
        samples: Samples,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> (Div, Div) {
        let mut view = View {
            comparison: self,
            controls,
            palette,
        };
        let mut bar = view.toolbar(w, cx);
        if let Some(index) = self.picker {
            return (bar, view.picker(index, w, cx));
        }
        let displays = self
            .panes
            .each_ref()
            .map(|pane| samples.display(palette, pane.tone, &pane.colors));
        let width = w.viewport_size().width;
        let contrast = if width >= px(680.) {
            displays
                .iter()
                .map(|d| d.contrast)
                .find(|c| c.notice().is_some())
                .unwrap_or_default()
        } else {
            displays[self.active as usize].contrast
        };
        if width < px(960.)
            && let Some(note) = samples.notice(contrast)
        {
            let tiny = width < px(340.);
            let visible = Samples::short_notice(note, tiny);
            bar = bar.child(
                view.notice("compare-display", tiny)
                    .aria_label(note)
                    .aria_description("Samples follow display settings. Color differences use the draft values.")
                    .child(visible),
            );
        }
        (bar, view.scenes(&displays, samples, w, cx))
    }
}

fn short_tone(tone: Appearance) -> &'static str {
    if tone == Appearance::WarmPaper {
        "Paper"
    } else {
        tone.label()
    }
}

struct View<'a> {
    comparison: &'a Comparison,
    controls: &'a mut FocusPool<Control>,
    palette: UiPalette,
}

impl View<'_> {
    fn button(
        &mut self,
        command: Command,
        label: impl Into<ButtonLabel>,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        ControlSpec::new(
            format!("compare-{command:?}"),
            Control::Compare(command),
            label,
            Action::Compare(command),
        )
        .enabled(self.comparison.enabled(command))
        .primary(command == Command::Try && self.comparison.trial.is_some())
        .draw(self.controls, self.palette, false, w, cx)
        .px(px(8.))
        .h(px(28.))
    }

    fn notice(&self, id: &'static str, tiny: bool) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Status)
            .text_color(rgb(self.palette.muted))
            .text_size(self.palette.interface.px(if tiny { 10. } else { 12. }))
            .when(tiny, |d| d.line_height(self.palette.interface.line(13.)).text_center())
    }

    fn toolbar(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let c = self.comparison;
        let compact = w.viewport_size().width < px(680.);
        let side = c.active.label();
        let tiny = w.viewport_size().width < px(340.);
        let mut bar = div()
            .flex()
            .gap(px(4.))
            .when(tiny, |d| d.gap(px(1.)))
            .items_center()
            .min_h(px(28.).max(self.palette.interface.px(13.) * 2.));
        if c.trial.is_none() {
            let back = if c.picker.is_some() {
                "Back to comparison"
            } else {
                "Back to draft"
            };
            let label = if compact {
                ButtonLabel::icon(Icon::ArrowLeft, back)
            } else {
                ButtonLabel::leading(Icon::ArrowLeft, back)
            };
            bar = bar.child(
                self.button(Command::Back, label, w, cx)
                    .when(compact, |b| b.w(px(28.)).px_0())
                    .tooltip(move |w, cx| Tooltip::new(format!("{back} · Esc")).build(w, cx)),
            );
            if c.picker.is_some() {
                return bar;
            }
            let tone = format!("Change tone for {side}");
            let label = if compact {
                ButtonLabel::icon(Icon::Brightness, tone.clone())
            } else {
                ButtonLabel::leading(Icon::Brightness, tone.clone())
            };
            bar = bar.child(
                self.button(Command::Tone, label, w, cx)
                    .aria_label(tone.clone())
                    .aria_keyshortcuts("Control+L")
                    .when(compact, |b| b.w(px(28.)).px_0())
                    .tooltip(move |w, cx| Tooltip::new(format!("{tone} · Ctrl+L")).build(w, cx)),
            );
        }
        if compact && !c.enabled(Command::Try) {
            let wrap = w.viewport_size().width < px(460.);
            let (verb, action) = if c.needs_keep() {
                ("Keep", "Keep artwork")
            } else {
                ("Save", "Save draft")
            };
            let hint = format!("{action} to try {side} on the desktop.");
            return bar.child(
                self.notice("compare-save", wrap)
                    .aria_label(hint.clone())
                    .child(if wrap {
                        format!("{verb} to\ntry {side}")
                    } else {
                        format!("{action} to try {side}")
                    })
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
            );
        }
        let (short, name) = if c.trial.is_some() {
            ("Cancel".to_owned(), "Cancel desktop preview".to_owned())
        } else {
            (format!("Try {side}"), format!("Try {side} on desktop"))
        };
        let help = if c.enabled(Command::Try) {
            format!("{name} · Ctrl+T")
        } else {
            c.try_hint().to_owned()
        };
        bar.child(
            self.button(Command::Try, if compact { short } else { name.clone() }, w, cx)
                .aria_label(name)
                .aria_keyshortcuts("Control+T")
                .when(tiny, |d| d.px(px(4.)))
                .tooltip(move |w, cx| Tooltip::new(help.clone()).build(w, cx)),
        )
    }

    fn picker(&mut self, cursor: usize, w: &Window, cx: &mut Context<Studio>) -> Div {
        let p = self.palette;
        let c = self.comparison;
        let mut list = scroll::follow(div(), &c.list, false, None)
            .id("compare-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&c.list);
        for (i, design) in c.designs.iter().enumerate() {
            let name = design.name().to_owned();
            let chosen = i == c.pane(c.active).index;
            let tone = if chosen {
                c.pane(c.active).tone
            } else {
                design.variant()
            };
            let caption = design.saved().map_or_else(
                || format!("{} · Unsaved", tone.label()),
                |row| format!("{} · Revision {}", tone.label(), row.info.revision),
            );
            let command = Command::Pick(i);
            let handle = self
                .controls
                .handle(Control::Compare(command), cx)
                .tab_stop(i == cursor);
            let focused = handle.is_focused(w);
            let description = format!("{name} · {caption}");
            let row = div()
                .id(("compare-choice", i))
                .role(Role::Button)
                .aria_label(description.clone())
                .aria_toggled(toggled(chosen))
                .aria_disabled(false)
                .track_focus(&handle)
                .map(|d| scroll::target(d, focused))
                .cursor_pointer()
                .w_full()
                .h(px(52.))
                .rounded(px(7.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_2()
                .border_color(if focused {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .when(focused, Styled::border_dashed)
                .when(chosen, |d| d.bg(rgba(p.selection_bg())))
                .when(!chosen, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().truncate().font_weight(p.interface.emphasis()).child(name))
                        .child(
                            div()
                                .truncate()
                                .text_color(rgb(p.muted))
                                .text_size(p.interface.px(12.))
                                .child(if w.viewport_size().width < px(320.) {
                                    let shade = short_tone(tone);
                                    design.saved().map_or_else(
                                        || format!("{shade} · Unsaved"),
                                        |row| format!("{shade} · Rev. {}", row.info.revision),
                                    )
                                } else {
                                    caption
                                }),
                        ),
                )
                .when(chosen, |d| {
                    d.child(p.icon(Icon::Check, compact::signal(p), 15.).flex_none())
                })
                .tooltip(move |w, cx| Tooltip::new(description.clone()).build(w, cx));
            let target = cx.weak_entity();
            list = list.child(bind_activate(row, true, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Compare(command), w, cx));
            }));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p(px(4.))
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(500.))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(4.))
                            .font_weight(p.interface.emphasis())
                            .child(format!("Choose draft {}", c.active.label())),
                    )
                    .child(list),
            )
    }

    fn heading(
        &mut self,
        side: Side,
        display: &DisplayColors,
        samples: Samples,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Div {
        let c = self.comparison;
        let p = self.palette;
        let design = c.design(side);
        let active = c.active == side;
        let small = w.viewport_size().width < px(460.);
        let name = design.name().to_owned();
        let tone = c.pane(side).tone.label();
        let suffix = if matches!(design, Design::Working(_)) {
            " · Unsaved"
        } else {
            ""
        };
        let label = format!("{} · {name} · {tone}{suffix}", side.label());
        let compact_idea = active
            && w.viewport_size().width < px(340.)
            && design.saved().is_some_and(|row| row.info.suggestion.is_some());
        let primary = if active {
            ButtonLabel::leading(Icon::Check, side.label())
        } else {
            ButtonLabel::from(side.label())
        };
        let notice = samples.notice(display.contrast);
        let details = notice.map_or_else(|| label.clone(), |note| format!("{label} · {note}"));
        let select = self
            .button(Command::Select(side), primary, w, cx)
            .aria_label(label)
            .when(c.trying(), |d| d.opacity(1.))
            .aria_toggled(toggled(active))
            .aria_keyshortcuts(side.label())
            .when_some(notice, StatefulInteractiveElement::aria_description)
            .flex_1()
            .min_w_0()
            .justify_start()
            .px(px(4.))
            .gap(px(4.))
            .when(active, |d| d.bg(rgba(p.selection_bg())))
            .when(compact_idea, |d| {
                let style = name
                    .trim_end_matches(|c: char| c.is_ascii_digit())
                    .trim_end()
                    .rsplit(' ')
                    .next()
                    .unwrap_or(&name);
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .line_height(p.interface.line(12.))
                        .text_size(p.interface.px(10.))
                        .child(
                            div()
                                .debug_selector(|| "Compared suggestion".into())
                                .truncate()
                                .child(style.to_owned()),
                        )
                        .child(
                            div()
                                .debug_selector(|| "Compared tone".into())
                                .child(short_tone(c.pane(side).tone)),
                        ),
                )
            })
            .when(!compact_idea && (!small || active), |d| {
                d.child(div().flex_1().min_w_0().truncate().child(name)).child(
                    div()
                        .when(active, |d| d.debug_selector(|| "Compared tone".into()))
                        .flex_none()
                        .text_size(p.interface.px(12.))
                        .child(if small {
                            short_tone(c.pane(side).tone).to_owned()
                        } else {
                            format!("{tone}{suffix}")
                        }),
                )
            })
            .when(w.viewport_size().width >= px(960.), |d| {
                d.when_some(notice, |d, note| {
                    d.child(
                        div()
                            .text_color(rgb(p.muted))
                            .text_size(p.interface.px(12.))
                            .child(note),
                    )
                })
            })
            .tooltip(move |w, cx| Tooltip::new(details.clone()).build(w, cx));
        let choose = format!("Choose draft {}", side.label());
        let arrow = self
            .button(
                Command::Choose(side),
                ButtonLabel::icon(Icon::ChevronDown, choose.clone()),
                w,
                cx,
            )
            .w(px(26.))
            .px_0()
            .tooltip(move |w, cx| Tooltip::new(format!("{choose} · Ctrl+B")).build(w, cx));
        div()
            .flex()
            .items_center()
            .min_w_0()
            .when(small && !active, |d| d.w(px(52.)).flex_none())
            .when(!small || active, Styled::flex_1)
            .child(select)
            .child(arrow)
    }

    fn differences(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let c = self.comparison;
        let p = self.palette;
        let width = w.viewport_size().width;
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .text_size(p.interface.px(12.));
        let Some(change) = c.changes.get(c.index) else {
            return bar.child(
                div()
                    .id("compare-equal")
                    .role(Role::Status)
                    .aria_label("Same colors")
                    .child("Same colors"),
            );
        };
        let scene = SCENES[change.scene].title;
        let position = format!("{} / {}", c.index + 1, c.changes.len());
        let role = change.role.label();
        let description = format!(
            "{position} · {role} · {scene} · A {} · B {} · Underlined in the samples",
            hex(change.a),
            hex(change.b)
        );
        let details = div()
            .id("compare-change")
            .role(Role::Status)
            .aria_label(description.clone())
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(8.))
            .when(width >= px(340.), |d| {
                d.child(div().text_color(rgb(p.muted)).child(position))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(p.interface.emphasis())
                    .child(role),
            )
            .when(width >= px(680.), |d| {
                d.child(div().text_color(rgb(p.muted)).child(format!("Underlined in {scene}")))
            })
            .when(width >= px(280.), |d| {
                d.children([("A", change.a), ("B", change.b)].map(|(side, color)| {
                    div()
                        .flex()
                        .gap(px(4.))
                        .items_center()
                        .child(compact::color_sample(p, color).size(px(13.)).rounded_full())
                        .when(width >= px(540.), |d| {
                            d.child(
                                div()
                                    .font(p.mono.font())
                                    .text_size(p.mono.px(12.))
                                    .child(format!("{side} {}", hex(color))),
                            )
                        })
                }))
            })
            .tooltip(move |w, cx| Tooltip::new(description.clone()).build(w, cx));
        let mut step = |next| {
            let (name, icon, key) = if next {
                ("Next color difference", Icon::ChevronRight, "N")
            } else {
                ("Previous color difference", Icon::ChevronLeft, "P")
            };
            self.button(Command::Step(next), ButtonLabel::icon(icon, name), w, cx)
                .w(px(26.))
                .px_0()
                .h(px(25.))
                .aria_keyshortcuts(key)
                .tooltip(move |w, cx| Tooltip::new(format!("{name} · {key}")).build(w, cx))
        };
        bar.child(step(false)).child(details).child(step(true))
    }

    fn scenes(&mut self, displays: &[DisplayColors; 2], samples: Samples, w: &Window, cx: &mut Context<Studio>) -> Div {
        let c = self.comparison;
        let p = self.palette;
        let width = w.viewport_size().width;
        let dual = width >= px(680.);
        let tight = w.viewport_size().height < px(260.);
        let change = c.changes.get(c.index);
        let mut content = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!tight, |d| d.py(px(8.)).gap(px(4.)))
            .when(dual, |d| d.px(px(12.)))
            .when(!dual, |d| d.px(px(4.)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(12.))
                    .children(Side::BOTH.map(|side| self.heading(side, &displays[side as usize], samples, w, cx))),
            );
        if c.trial.is_none() {
            content = content.child(self.differences(w, cx));
        }
        if let Some(message) = c.status().filter(|_| dual || c.enabled(Command::Try)) {
            content = content.child(
                div()
                    .id("compare-message")
                    .role(Role::Status)
                    .aria_label(message.clone())
                    .text_center()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(
                        div()
                            .debug_selector(|| "Preview message".into())
                            .child(if tight && width < px(570.) {
                                c.brief()
                            } else {
                                message.clone()
                            }),
                    )
                    .tooltip(move |w, cx| Tooltip::new(message.clone()).build(w, cx)),
            );
        }
        let scenes = div()
            .when(!c.browsing, |d| scroll::follow(d, &c.scenes, true, None))
            .debug_selector(|| "Comparison viewport".into())
            .id("compare-scenes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&c.scenes)
            .on_scroll(cx.listener(|s, _, _, _| {
                if let Some(view) = &mut s.comparison {
                    view.browsing = true;
                }
            }))
            .children(SCENES.iter().enumerate().map(|(index, scene)| {
                div()
                    .w_full()
                    .flex()
                    .gap(px(12.))
                    .when(!tight || index + 1 < SCENES.len(), |d| d.pb(px(12.)))
                    .children(
                        Side::BOTH
                            .into_iter()
                            .filter(|side| dual || *side == c.active)
                            .map(|side| {
                                let colors = &displays[side as usize].colors;
                                let mark = change.filter(|d| d.scene == index).map(|d| d.role);
                                div()
                                    .id((side.label(), index))
                                    .role(Role::Group)
                                    .aria_label(format!("{} · {}", side.label(), scene.title))
                                    .when_some(mark, |d, role| {
                                        d.aria_description(format!("Underlined · {}", role.label()))
                                    })
                                    .flex_1()
                                    .min_w_0()
                                    .child(review::scene(scene, colors, p, mark, width < px(340.)))
                            }),
                    )
            }));
        content.child(scenes)
    }
}
