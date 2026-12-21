// SPDX-License-Identifier: MIT

use super::{AppRule, Control, Picker, Target, WindowsPage};
use crate::{
    Settings,
    layout::Layout,
    pages::{
        SettingsPage, choices,
        common::{PageAction, message_card, page_action_button, page_header, toggled},
    },
    theme::Palette,
};
use crowbar_actions::windows::placement::Placement;
use crowbar_ui::{Icon, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, card, section_header, toggle_pill};
use gpui::{Context, Div, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(super) fn percent(bp: u16) -> String {
    let value = format!("{}.{:02}", bp / 100, bp % 100);
    format!("{}%", value.trim_end_matches('0').trim_end_matches('.'))
}

pub(super) fn summary(rect: Placement) -> String {
    format!(
        "Left {} · Top {} · {} × {}",
        percent(rect.x_bp),
        percent(rect.y_bp),
        percent(rect.width_bp),
        percent(rect.height_bp)
    )
}

pub(super) fn pixels(x: i32, y: i32, width: i32, height: i32) -> String {
    format!("Left {x} · Top {y} · {width} × {height} px")
}

fn description(rule: Option<&AppRule>) -> String {
    match rule {
        None => "Choose how this app opens.".into(),
        Some(AppRule::AppDefault {}) => "App default".into(),
        Some(AppRule::Custom { placement: p }) if p.apply_size => {
            format!("Custom · {} × {}", percent(p.width_bp), percent(p.height_bp))
        }
        Some(AppRule::Custom { placement: p }) => {
            format!("Position only · Left {}, Top {}", percent(p.x_bp), percent(p.y_bp))
        }
    }
}

fn icon(id: &str) -> Icon {
    Icon::native(&format!("{id}.desktop")).unwrap_or(match id {
        "foot" | "com.mitchellh.ghostty" => Icon::Terminal,
        "chromium" | "chromium-browser" | "firefox" => Icon::Browser,
        _ => Icon::Application,
    })
}

fn preview(rect: Option<Placement>, display: (i32, i32), usable: Option<(i32, i32)>, p: Palette, narrow: bool) -> Div {
    let (width, height) = (display.0.max(1) as f32, display.1.max(1) as f32);
    let (max_width, max_height) = if narrow { (104., 54.) } else { (176., 110.) };
    let scale = (max_width / width).min(max_height / height);
    let (w, screen_height) = (width * scale, height * scale);
    let h = usable.map_or(screen_height * 0.91, |(_, pixels)| {
        (pixels as f32 * scale).min(screen_height)
    });
    let bar = (screen_height - h) / 3.;
    let shown = rect.unwrap_or(Placement {
        x_bp: 600,
        y_bp: 700,
        width_bp: 5600,
        height_bp: 6100,
        apply_size: false,
    });
    let (x, y) = (w * f32::from(shown.x_bp) / 10000., h * f32::from(shown.y_bp) / 10000.);
    let (rw, rh) = (
        w * f32::from(shown.width_bp) / 10000.,
        h * f32::from(shown.height_bp) / 10000.,
    );
    let step = 32. * scale;
    let direction = |at: f32, size: f32, limit: f32| {
        if at + size + step <= limit {
            step
        } else if at >= step {
            -step
        } else {
            0.
        }
    };
    let (dx, dy) = (direction(x, rw, w), direction(y, rh, h));
    let mut desktop = div()
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(screen_height))
        .bg(rgb(p.canvas))
        .rounded(px(6.))
        .overflow_hidden()
        .when(bar > 0., |screen| {
            screen
                .child(div().absolute().top_0().w_full().h(px(bar)).bg(rgb(p.line)))
                .child(
                    div()
                        .absolute()
                        .bottom(px(bar / 3.))
                        .left(px(w * 0.25))
                        .w(px(w * 0.5))
                        .h(px(bar * 4. / 3.))
                        .rounded_full()
                        .bg(rgb(p.line)),
                )
        });
    for depth in [2., 1., 0.] {
        let (left, top) = (x + dx * depth, y + dy * depth);
        if left < 0. || top < 0. || left + rw > w + 0.01 || top + rh > h + 0.01 {
            continue;
        }
        desktop = desktop.child(
            div()
                .absolute()
                .left(px(left))
                .top(px(bar + top))
                .w(px(rw.max(1.)))
                .h(px(rh.max(1.)))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if depth == 0. { p.accent } else { p.muted }))
                .when(depth > 0., |outline| outline.opacity(0.45))
                .when(depth == 0., |frame| {
                    frame
                        .bg(rgb(p.surface_elevated))
                        .overflow_hidden()
                        .child(div().w_full().h(px(4.)).bg(rgb(p.accent)))
                }),
        );
    }
    desktop
}

struct View<'a> {
    page: &'a WindowsPage,
    p: Palette,
    w: &'a Window,
    cx: &'a Context<'a, Settings>,
}

impl View<'_> {
    fn button(&self, key: Control, text: &'static str, primary: bool) -> Stateful<Div> {
        let focus = &self.page.focus[&key];
        let p = self.p;
        let target = match &key {
            Control::Guide(Some(app)) | Control::Pick(Some(app)) | Control::Reset(Some(app)) => {
                Some(self.page.desktop.name(app))
            }
            _ => None,
        };
        let accessible = match &key {
            Control::Guide(_) => "Set with guide window…",
            Control::Pick(_) => "Use an open window…",
            _ => text,
        };
        let label = target.map_or_else(|| accessible.to_owned(), |name| format!("{accessible} for {name}"));
        let button = page_action_button(
            PageAction {
                id: focus.into(),
                focus,
                label: text.into(),
                p,
                primary,
                enabled: self.page.enabled(&key),
            },
            self.w,
            self.cx,
            move |this, w, cx| {
                this.navigation.browsing = false;
                this.navigation.reveal = true;
                this.pages.windows.activate(key.clone(), p, w, cx);
            },
        );
        button
            .aria_label(label)
            .flex_none()
            .max_w_full()
            .px(px(10.))
            .when(Layout::fit(self.w) == Layout::Compact, |d| {
                d.h(px(32.)).px(px(7.)).text_size(p.interface.px(TEXT_SUPPORTING))
            })
            .map(|d| crate::scroll::target(d, focus.is_focused(self.w)))
    }

    fn switch(&self, key: Control, label: &'static str, checked: bool, target: Option<&str>) -> Stateful<Div> {
        let p = self.p;
        let enabled = self.page.enabled(&key);
        let name = target.map_or_else(
            || label.to_owned(),
            |app| format!("{label} for {}", self.page.desktop.name(app)),
        );
        let switch = choices::control(&self.page.focus[&key], p, self.w, enabled)
            .role(Role::Switch)
            .aria_label(name)
            .aria_toggled(toggled(checked))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(p.interface.emphasis())
                    .child(label),
            )
            .when(!choices::stacked(self.w), |d| {
                d.child(div().text_color(rgb(p.muted)).child(if checked { "On" } else { "Off" }))
            })
            .child(toggle_pill(checked, p));
        choices::activate(switch, enabled, self.cx, move |this, w, cx| {
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            this.pages.windows.activate(key.clone(), p, w, cx);
        })
    }

    fn actions(&self, target: Target) -> Div {
        let global = target.is_none();
        let tight = self.w.viewport_size().width < px(340.);
        let guide = if global && !tight {
            "Set with guide window…"
        } else {
            "Set with guide…"
        };
        let pick = if global && !tight {
            "Use an open window…"
        } else {
            "Use open window…"
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(self.button(Control::Guide(target.clone()), guide, global))
            .child(self.button(Control::Pick(target.clone()), pick, false))
    }

    fn defaults(&self, rect: Option<Placement>) -> Div {
        let p = self.p;
        let tight = self.w.viewport_size().width < px(340.);
        let compact = Layout::fit(self.w) != Layout::Sidebar;
        let area = self.page.desktop.usable;
        let display = crate::display_size(self.w, self.cx)
            .map(|size| (f32::from(size.width) as i32, f32::from(size.height) as i32));
        let mut text = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .gap_1()
            .font_family(crowbar_ui::FONT_MONO)
            .text_size(p.mono.px(TEXT_SUPPORTING));
        let label = match rect {
            Some(r) if !r.apply_size => format!("Position only · Left {} · Top {}", percent(r.x_bp), percent(r.y_bp)),
            Some(r) => summary(r),
            None => "CrowbarOS default".into(),
        };
        text = text.child(
            div()
                .id("placement-summary")
                .role(Role::Label)
                .aria_label(label.clone())
                .child(label),
        );
        if let (Some(rect), Some((width, height))) = (rect, area) {
            let resolve = |n: i32, bp: u16| ((i64::from(n) * i64::from(bp) + 5000) / 10000) as i32;
            let w = resolve(width, rect.width_bp).max(1);
            let h = resolve(height, rect.height_bp).max(1);
            let x = resolve(width, rect.x_bp).min(width - w);
            let y = resolve(height, rect.y_bp).min(height - h);
            let px = if rect.apply_size {
                pixels(x, y, w, h)
            } else {
                format!("Left {x} · Top {y} px")
            };
            text = text.child(
                div()
                    .id("placement-pixels")
                    .role(Role::Label)
                    .aria_label(px.clone())
                    .text_color(rgb(p.muted))
                    .child(px),
            );
        } else if rect.is_none() {
            text = text.child(
                div()
                    .font(p.interface.font())
                    .text_color(rgb(p.muted))
                    .child("Each app chooses its opening size."),
            );
        }
        let size = self.switch(
            Control::ApplySize(None),
            "Apply default size",
            rect.is_none_or(|r| r.apply_size),
            None,
        );
        let reset = self.button(Control::Reset(None), "Reset to default", false);
        card(p)
            .when(compact, |d| d.p_2().gap_2())
            .child(section_header("Default placement", None, p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(tight, |row| row.flex_col().items_start())
                    .child(preview(rect, display.or(area).unwrap_or((1280, 960)), area, p, compact))
                    .child(text),
            )
            .child(self.actions(None))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .when(tight, |row| row.flex_col().items_start())
                    .child(size)
                    .child(reset),
            )
    }

    fn override_row(&self, app: String, rule: Option<&AppRule>) -> Stateful<Div> {
        let target = Some(app.clone());
        let p = self.p;
        let name = self.page.desktop.name(&app).to_owned();
        let state = description(rule);
        let enabled = matches!(rule, Some(AppRule::Custom { placement }) if placement.apply_size);
        let opt_out = rule == Some(&AppRule::AppDefault {});
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(p.icon(icon(&app), p.text, 20.).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().font_weight(p.interface.emphasis()).truncate().child(name.clone()))
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .text_size(p.interface.px(TEXT_SUPPORTING))
                            .child(state.clone()),
                    ),
            );
        card(p)
            .id(gpui::SharedString::from(format!("placement-app-{app}")))
            .role(Role::Group)
            .aria_label(format!("{name} · {state}"))
            .when(Layout::fit(self.w) != Layout::Sidebar, |d| d.p_2().gap_1())
            .child(header)
            .child(self.actions(target.clone()))
            .child(self.switch(
                Control::ApplySize(target.clone()),
                "Apply default size",
                enabled,
                Some(&app),
            ))
            .child(self.switch(
                Control::AppDefault(app.clone()),
                "Let app choose its own size & place",
                opt_out,
                Some(&app),
            ))
            .child(div().flex().child(self.button(
                Control::Reset(target),
                if rule.is_some() { "Remove override" } else { "Cancel" },
                false,
            )))
    }

    fn picker_row(&self, key: Control, app: &str, title: String, subtitle: String) -> Stateful<Div> {
        let p = self.p;
        let enabled = self.page.enabled(&key);
        let row = choices::control(&self.page.focus[&key], p, self.w, enabled)
            .aria_label(format!("{title} · {subtitle}"))
            .role(Role::Button)
            .child(p.icon(icon(app), p.text, 20.).flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(p.interface.emphasis()).child(title))
                    .child(
                        div()
                            .text_size(p.interface.px(TEXT_SUPPORTING))
                            .text_color(rgb(p.muted))
                            .truncate()
                            .child(subtitle),
                    ),
            );
        choices::activate(row, enabled, self.cx, move |this, w, cx| {
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            this.pages.windows.activate(key.clone(), p, w, cx);
        })
    }

    fn picker(&self, picker: &Picker) -> Div {
        let p = self.p;
        let desktop = &self.page.desktop;
        let (title, empty) = match picker {
            Picker::Apps => ("Add app override", "No more apps to add. Open an app, then refresh."),
            Picker::Windows(_) => (
                "Use an open window",
                "No matching windows. Float or snap a window first, then refresh.",
            ),
        };
        let mut body = card(p).p_2().gap_1().child(section_header(title, None, p));
        if self.page.state.is_loading() {
            body = body.child("Reading windows…");
        } else {
            if self.page.order.len() <= 1 {
                let hint = desktop.list_error.as_deref().unwrap_or(empty).to_owned();
                body = body.child(
                    div()
                        .id("placement-picker-empty")
                        .role(Role::Status)
                        .aria_label(hint.clone())
                        .text_color(rgb(p.muted))
                        .child(hint),
                );
            }
            for key in &self.page.order {
                match key {
                    Control::App(id) => {
                        body = body.child(self.picker_row(key.clone(), id, desktop.name(id).to_owned(), id.clone()));
                    }
                    Control::Window(id) => {
                        if let Some(w) = desktop.open.iter().find(|w| &w.id == id) {
                            let name = desktop.name(&w.app_id);
                            let title = if w.title.is_empty() {
                                name.to_owned()
                            } else {
                                w.title.clone()
                            };
                            body = body.child(self.picker_row(
                                key.clone(),
                                &w.app_id,
                                title,
                                format!("{name} · Workspace {}", w.workspace),
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        body.child(div().flex().child(self.button(Control::Back, "Cancel", false)))
    }
}

pub(super) fn render(page: &WindowsPage, p: Palette, w: &Window, cx: &Context<Settings>) -> Div {
    let view = View { page, p, w, cx };
    let root = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_3()
        .text_size(p.interface.px(TEXT_BODY))
        .on_key_down(cx.listener(|this, event, w, cx| this.pages.windows.move_focus(event, w, cx)))
        .children(page_header(
            "Windows",
            "Choose where new windows open and how large they are.",
            page.state.value().map(|report| report.live),
            p,
            w,
        ));
    let Some(report) = page.state.value() else {
        return root.child(message_card(p, page.footer_status()));
    };
    if let Some(picker) = &page.picker {
        return root.child(view.picker(picker));
    }
    let mut overrides = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_header("Per-app overrides", None, p))
        .when(report.settings.apps.is_empty() && page.adding.is_none(), |d| {
            d.child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(TEXT_LABEL))
                    .child("Give an app its own opening placement or let it choose its own size and place."),
            )
        })
        .child(
            div()
                .flex()
                .child(view.button(Control::Add, "Add app override…", false)),
        );
    for app in page.targets() {
        let rule = report.settings.apps.get(&app);
        overrides = overrides.child(view.override_row(app, rule));
    }
    root.child(view.defaults(report.settings.global)).child(overrides)
}
