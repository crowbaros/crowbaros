// SPDX-License-Identifier: MIT

use super::super::{Hint, Tools, catalog::picture_label, status};
use super::{AppearancePage, Browser, Command, Comparison, Palette, ProfileCompareArgs};
use crate::{
    ApplyProfile, Settings,
    layout::Layout,
    pages::{
        SettingsPage,
        choices::Rows,
        common::{PageAction, fresh_click, page_action_button},
    },
};
use crowbar_actions::appearance::profiles::{Difference, Preview};
use crowbar_ui::{
    ButtonLabel, Icon,
    compact::{focus_ring, keycap, search_field, shortcut},
};
use gpui::{Context, Div, Focusable, KeyDownEvent, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(in crate::pages::appearance) fn link(page: &AppearancePage, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let p = tools.palette;
    let icon = tools.width() < p.text_size().grow(336.);
    let label = if icon {
        ButtonLabel::icon(Icon::Palette, "Profiles")
    } else {
        "Profiles".into()
    };
    tools
        .link(
            "appearance-profiles",
            &page.profile_focus,
            label,
            !page.state.in_flight() && !page.state.load_error,
            |this, w, cx| {
                if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                    this.pages.appearance.toggle_profiles(w, cx);
                }
            },
        )
        .aria_description("Save and compare appearance profiles. Ctrl P")
        .aria_keyshortcuts("Control+P")
        .when(icon, |d| d.w(p.grow(28.)).px_0())
        .when(tools.width() >= p.text_size().grow(620.), |b| {
            b.gap_2().child(keycap("Ctrl+P", p))
        })
        .tooltip(move |_, cx| cx.new(|_| Hint("Profiles · Ctrl+P".into(), p)).into())
}

fn profile_name(name: &str) -> String {
    if name == "Current desktop" {
        format!("“{name}”")
    } else {
        name.into()
    }
}

fn compare_selectors(browser: &Browser, rows: &Rows<'_>, comparison: &Comparison) -> (Div, Div) {
    let names = browser
        .library
        .iter()
        .flat_map(|list| list.profiles.iter())
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    let target = comparison.to.summary.name.clone();
    let reference = browser.selected().and_then(|args| args.from);
    let from_names = std::iter::once(None)
        .chain(names.iter().filter(|name| **name != target).cloned().map(Some))
        .collect::<Vec<_>>();
    let label = |from: &Option<String>| from.as_deref().map_or_else(|| "Current desktop".into(), profile_name);
    let from_options = from_names
        .iter()
        .map(|name| (label(name), *name == reference))
        .collect::<Vec<_>>();
    let to = target.clone();
    let left = rows.row(
        &browser.from,
        label(&reference),
        from_options,
        move |this, index, cx| {
            let page = &mut this.pages.appearance;
            if let Some(browser) = &mut page.profiles {
                browser.select(
                    page.state.paths.clone(),
                    ProfileCompareArgs {
                        from: from_names[index].clone(),
                        to: to.clone(),
                    },
                    cx,
                );
            }
        },
    );
    let to_options = names
        .iter()
        .map(|name| (profile_name(name), *name == target))
        .collect::<Vec<_>>();
    let right = rows.row(
        &browser.to,
        profile_name(&target),
        to_options,
        move |this, index, cx| {
            let page = &mut this.pages.appearance;
            if let Some(browser) = &mut page.profiles {
                let to = names[index].clone();
                let from = if reference.as_ref() == Some(&to) {
                    Some(target.clone())
                } else {
                    reference.clone()
                };
                browser.select(page.state.paths.clone(), ProfileCompareArgs { from, to }, cx);
            }
        },
    );
    (left, right)
}

fn sample(side: &Preview, selector: Div, target: bool, p: Palette) -> Div {
    let which = if target { "profile-target" } else { "profile-reference" };
    let title = side.summary.theme_label();
    let surface = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .rounded(px(10.))
        .bg(rgb(p.surface))
        .p_2()
        .child(selector)
        .child(
            status(p, (which, 0usize), title, p.text)
                .px_2()
                .text_size(p.interface.px(15.))
                .font_weight(p.interface.emphasis()),
        )
        .child(status(p, (which, 1usize), side.summary.style(), p.muted).px_2())
        .when_some(side.renamed_from.as_ref(), |d, old| {
            d.child(status(p, (which, 2usize), format!("Renamed from {old}"), p.muted).px_2())
        })
        .when_some(side.unavailable.as_ref(), |d, error| {
            d.child(status(p, (which, 3usize), error, p.text).px_2())
        });
    surface.when_some(side.swatches, |d, colors| {
        let description = ["Canvas", "Surface", "Text", "Accent", "Focus"]
            .into_iter()
            .zip(colors)
            .map(|(name, color)| format!("{name} #{color:06x}"))
            .collect::<Vec<_>>()
            .join(", ");
        d.child(
            div()
                .id((which, 4usize))
                .role(Role::Image)
                .aria_label(description)
                .flex()
                .mx_2()
                .my_1()
                .h(p.grow(24.))
                .rounded(px(6.))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(p.line))
                .children(colors.map(|color| div().flex_1().h_full().bg(rgb(color)))),
        )
    })
}

fn artwork(side: &Preview, label: &str) -> String {
    if side.summary.personal_theme {
        return label.to_owned();
    }
    let Some(name) = side.appearance.as_ref().and_then(|a| a.background.as_deref()) else {
        return picture_label(true, label);
    };
    label.replacen(name, &picture_label(true, name), 1)
}

fn difference_labels(comparison: &Comparison, change: &Difference) -> (String, String) {
    if change.label == "Wallpaper" {
        let from = artwork(&comparison.from, &change.from);
        let to = artwork(&comparison.to, &change.to);
        if from != to {
            return (from, to);
        }
    }
    (change.from.clone(), change.to.clone())
}

fn differences(comparison: &Comparison, stacked: bool, p: Palette) -> Div {
    let changes = &comparison.differences;
    let title = match changes.len() {
        _ if comparison.from.unavailable.is_some() || comparison.to.unavailable.is_some() => {
            "Comparison incomplete".into()
        }
        0 => "No differences".into(),
        1 => "1 difference".into(),
        n => format!("{n} differences"),
    };
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .flex_shrink_0()
        .child(
            div()
                .id("profile-differences")
                .role(Role::Heading)
                .aria_label(title.clone())
                .text_size(p.interface.px(15.))
                .font_weight(p.interface.emphasis())
                .child(title),
        )
        .children(changes.iter().enumerate().map(|(index, diff)| {
            let (from, to) = difference_labels(comparison, diff);
            let value = |choice: String| div().min_w_0().when(!stacked, Styled::flex_1).child(choice);
            div()
                .id(("profile-difference", index))
                .role(Role::Group)
                .aria_label(format!("{} · {from} → {to}", diff.label))
                .min_w_0()
                .flex()
                .gap_2()
                .py_1()
                .border_t_1()
                .border_color(rgb(p.line))
                .text_size(p.interface.px(13.))
                .when(stacked, |d| d.flex_col().gap_1())
                .child(
                    div()
                        .when(!stacked, |d| d.w(p.grow(118.)).flex_none())
                        .font_weight(p.interface.emphasis())
                        .child(diff.label.clone()),
                )
                .child(value(from).text_color(rgb(p.muted)))
                .child(
                    p.icon(if stacked { Icon::ArrowDown } else { Icon::ArrowRight }, p.muted, 15.)
                        .flex_none(),
                )
                .child(value(to))
        }))
}

impl Browser {
    fn actions(&self, tools: &Tools<'_, '_>, busy: bool) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let compact = tools.width() < p.text_size().grow(490.);
        let icons = tools.width() < p.text_size().grow(278.) || Layout::short(window);
        let show_undo = self.undo_revision.is_some();
        let enable_apply = self.can_apply() && !busy;
        let back = if show_undo { "Done" } else { "Cancel" };
        let cancel = tools
            .link(
                "profiles-cancel",
                &self.cancel,
                if icons {
                    ButtonLabel::icon(Icon::Close, back)
                } else {
                    back.into()
                },
                !busy,
                |this, w, cx| {
                    if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                        this.pages.appearance.toggle_profiles(w, cx);
                    }
                },
            )
            .aria_keyshortcuts("Escape")
            .when(icons, |b| {
                b.w(px(28.))
                    .px_0()
                    .tooltip(move |_, cx| cx.new(|_| Hint(back.into(), p)).into())
            })
            .aria_description("Return to Appearance. Escape");
        let refresh = tools
            .link(
                "profiles-refresh",
                &self.refresh,
                ButtonLabel::icon(Icon::Refresh, "Refresh profiles"),
                !busy && self.loading.is_none(),
                |this, w, cx| {
                    if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                        this.pages.appearance.close_choices(w, cx);
                        this.pages.appearance.refresh(cx);
                    }
                },
            )
            .w(p.grow(32.))
            .px_0()
            .aria_keyshortcuts("F5")
            .aria_description("Reload saved profiles. F5")
            .tooltip(move |_, cx| cx.new(|_| Hint("Refresh profiles · F5".into(), p)).into());
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .when(compact, Styled::gap_1)
            .child(refresh)
            .child(cancel)
            .when(show_undo, |d| {
                d.child(
                    tools
                        .link(
                            "profiles-undo",
                            &self.undo,
                            if icons {
                                ButtonLabel::icon(Icon::Undo, "Undo")
                            } else {
                                "Undo".into()
                            },
                            !busy && self.loading.is_none(),
                            |this, w, cx| {
                                if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                                    this.pages.appearance.undo_profile(w, cx);
                                }
                            },
                        )
                        .aria_keyshortcuts("Control+Z")
                        .aria_description("Restore your previous desktop. Ctrl Z")
                        .when(icons, |b| {
                            b.w(px(28.))
                                .px_0()
                                .tooltip(move |_, cx| cx.new(|_| Hint("Undo · Ctrl+Z".into(), p)).into())
                        })
                        .when(!compact, |b| b.gap_2().child(keycap("Ctrl+Z", p))),
                )
            })
            .when_some(self.comparison.as_ref(), |d, comparison| {
                let label = format!("Apply {}", comparison.to.summary.name);
                let button = page_action_button(
                    PageAction {
                        id: "profiles-apply".into(),
                        focus: &self.apply,
                        label: if icons {
                            ButtonLabel::icon(Icon::Check, "Apply profile")
                        } else {
                            "Apply profile".into()
                        },
                        p,
                        primary: true,
                        enabled: enable_apply,
                    },
                    window,
                    cx,
                    apply,
                )
                .aria_label(label)
                .when(enable_apply, |button| {
                    button
                        .aria_keyshortcuts("Control+Enter")
                        .aria_description("Apply the profile under To. Ctrl Enter")
                })
                .h(p.grow(34.))
                .px_3()
                .rounded(px(8.))
                .whitespace_nowrap()
                .when(compact, |b| crate::layout::small(p, b))
                .when(icons, |b| {
                    b.w(px(28.))
                        .px_0()
                        .tooltip(move |_, cx| cx.new(|_| Hint("Apply profile".into(), p)).into())
                })
                .when(self.apply.is_focused(window), |b| focus_ring(b, p))
                .map(fresh_click);
                d.child(button)
            })
    }

    fn fixed_form(tools: &Tools<'_, '_>) -> bool {
        let threshold = if tools.width() < tools.palette.text_size().grow(290.) {
            340.
        } else {
            250.
        };
        Layout::height(tools.window) >= tools.palette.text_size().grow(threshold)
    }

    fn naming(&self, tools: &Tools<'_, '_>, busy: bool) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let input = search_field(&self.name, None, p, window, cx).pr_2().flex_1();
        let enabled =
            !busy && self.library.is_some() && self.loading.is_none() && !self.name.read(cx).text().trim().is_empty();
        let button = page_action_button(
            PageAction {
                id: "profiles-save".into(),
                focus: &self.save,
                label: "Save profile".into(),
                p,
                primary: self.count() == 0,
                enabled,
            },
            window,
            cx,
            |this, w, cx| {
                if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                    this.pages.appearance.profile_command(Command::Save, w, cx);
                }
            },
        )
        .aria_description("Save the current desktop under a new name. Enter in Profile name")
        .h(p.grow(34.))
        .px_3()
        .rounded(px(8.))
        .whitespace_nowrap()
        .when(tools.width() < p.text_size().grow(360.), |d| crate::layout::small(p, d))
        .when(self.save.is_focused(window), |button| focus_ring(button, p))
        .map(fresh_click);
        let stacked = tools.width() < p.text_size().grow(290.);
        let scroll = !Self::fixed_form(tools);
        div()
            .flex()
            .items_center()
            .gap_2()
            .when(stacked, |d| d.flex_col().items_start())
            .child(crate::scroll::target(
                input.when(stacked, |i| i.w_full().flex_none()),
                scroll && self.name.focus_handle(cx).is_focused(window),
            ))
            .child(crate::scroll::target(button, scroll && self.save.is_focused(window)))
    }

    fn form(&self, page: &AppearancePage, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_none()
            .child(
                div()
                    .id("profiles-heading")
                    .role(Role::Heading)
                    .aria_label("Appearance profiles")
                    .text_size(p.interface.px(18.))
                    .font_weight(p.interface.emphasis())
                    .child("Profiles"),
            )
            .child(
                status(
                    p,
                    "profile-current",
                    format!("Save the current desktop · {}", page.state.saved_name()),
                    p.muted,
                )
                .truncate(),
            )
            .child(self.naming(tools, page.state.in_flight()))
    }

    fn footer(&self, tools: &Tools<'_, '_>, busy: bool) -> Div {
        let p = tools.palette;
        let message = if busy {
            "Saving…"
        } else if self.loading.is_some() {
            "Checking profiles…"
        } else if let Some(note) = &self.notice {
            note.as_str()
        } else if self.count() == 0 {
            "No profiles yet. Name your current desktop to save it here."
        } else if self.comparison.as_ref().is_some_and(|c| c.to.is_current) {
            "This profile matches your desktop."
        } else {
            "Compare profiles before applying one."
        };
        let stacked = !Layout::short(tools.window) && tools.width() < p.text_size().grow(570.);
        let wrap = Layout::height(tools.window) >= p.text_size().grow(320.);
        let caption = gpui::SharedString::from(message.to_owned());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .bg(rgb(p.surface))
            .py_2()
            .when(Layout::fit(tools.window) == Layout::Compact, |d| d.py_1().gap_1())
            .when(stacked, |d| d.flex_col().items_end())
            .child(
                status(p, "profiles-notice", message, p.text)
                    .text_size(p.interface.px(13.))
                    .line_height(p.interface.line(18.))
                    .when(stacked, Styled::w_full)
                    .when(!stacked, Styled::flex_1)
                    .when(wrap, |d| d.line_clamp(3).text_ellipsis())
                    .when(!wrap, Styled::truncate)
                    .tooltip(move |_, cx| cx.new(|_| Hint(caption.clone(), p)).into()),
            )
            .child(self.actions(tools, busy))
    }

    pub(in crate::pages::appearance) fn render(&self, page: &AppearancePage, tools: Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = tools;
        let busy = page.state.in_flight();
        let stacked = tools.width() < p.text_size().grow(520.);
        let rows = page
            .inspector
            .choices
            .rows(
                |this| &mut this.pages.appearance.inspector.choices,
                !busy && self.loading.is_none(),
                p,
                window,
                cx,
            )
            .within(&page.scroll, &self.reader);
        let comparison = div()
            .id("profile-comparison")
            .track_focus(&self.reader)
            .role(Role::Group)
            .aria_label("Compare appearance profiles")
            .aria_description("Shift Page Down and Shift Page Up scroll. Escape returns to Appearance.")
            .flex()
            .flex_col()
            .gap_3()
            .flex_shrink_0()
            .when(!Self::fixed_form(&tools), |d| d.child(self.form(page, &tools)))
            .when_some(self.comparison.as_ref(), |d, comparison| {
                let (left, right) = compare_selectors(self, &rows, comparison);
                d.child(
                    div()
                        .flex()
                        .gap_3()
                        .min_w_0()
                        .when(stacked, Styled::flex_col)
                        .child(sample(&comparison.from, left, false, p).when(!stacked, Styled::flex_1))
                        .child(sample(&comparison.to, right, true, p).when(!stacked, Styled::flex_1)),
                )
                .child(differences(comparison, stacked, p))
            })
            .child(status(
                p,
                "profile-preserved",
                "Text size, accessibility, locks, app choices and displays stay as they are.",
                p.muted,
            ))
            .when(self.comparison.is_some() && !stacked, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .flex_wrap()
                        .when(!busy && self.can_apply(), |d| {
                            d.child(shortcut("Ctrl+Enter", "Apply profile", p))
                        })
                        .child(shortcut("Esc", "Back", p))
                        .child(shortcut("Shift+PgDn", "Scroll", p)),
                )
            });
        div().child(comparison)
    }
}

impl AppearancePage {
    pub(crate) fn profile_frame(
        &self,
        viewport: Div,
        p: Palette,
        inset: f32,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let Some(browser) = &self.profiles else { return viewport };
        let tools = Tools { palette: p, window, cx };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .font(p.interface.font())
            .key_context("AppearanceProfiles")
            .on_action(cx.listener(|this, _: &ApplyProfile, w, cx| apply(this, w, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                let page = &this.pages.appearance;
                let Some(browser) = &page.profiles else { return };
                if !this.close_guard.confirming_close && crate::scroll::page(&page.scroll, event) {
                    w.focus(&browser.reader, cx);
                    this.navigation.browsing = true;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .when(Browser::fixed_form(&tools), |d| {
                d.child(browser.form(self, &tools).px(px(inset)).pt_2())
            })
            .child(viewport)
            .child(browser.footer(&tools, self.state.in_flight()).px(px(inset)))
    }
}

fn apply(this: &mut Settings, w: &mut Window, cx: &mut Context<Settings>) {
    if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
        this.pages.appearance.profile_command(Command::Apply, w, cx);
    }
}
