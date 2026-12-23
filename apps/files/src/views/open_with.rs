// SPDX-License-Identifier: MIT

use super::{icons::icon_button, menu};
use crate::{
    FilesApp,
    app_icon::AppIcon,
    focus::ControlFocus,
    state::{OpenWith, OpenWithApps},
};
use crowbar_actions::open_with::{FileApp, FileApps};
use crowbar_ui::{Icon, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, UiPalette};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Role, SharedString, Stateful, Window, div, img, prelude::*, px, rgb,
};

pub(super) const OPEN_WITH: &str = "ctx-open-with";
const BACK: &str = "open-with-back";
const OTHER_APPS: &str = "open-with-others";
const TRY_AGAIN: &str = "open-with-again";
const DEFAULT_APPS: &str = "open-with-default-apps";
pub(super) const WIDTH: f32 = 320.;
const ICON: f32 = 18.;

fn app_control(app: &FileApp) -> ElementId {
    SharedString::from(format!("open-with:{}", app.id)).into()
}

impl OpenWith {
    fn listed(&self) -> impl Iterator<Item = (&FileApp, bool)> {
        let found = match &self.apps {
            OpenWithApps::Found(found) => Some(found),
            OpenWithApps::Finding | OpenWithApps::Failed(_) => None,
        };
        let (default, apps) = match found {
            Some(found) if self.others => (None, found.others.as_slice()),
            Some(found) => (found.default.as_ref(), found.handlers.as_slice()),
            None => (None, &[][..]),
        };
        default
            .into_iter()
            .map(|app| (app, true))
            .chain(apps.iter().map(|app| (app, false)))
    }

    pub(crate) fn icons(&self) -> impl Iterator<Item = String> {
        self.listed()
            .filter(|(app, _)| Icon::base_app(&app.id).is_none())
            .filter_map(|(app, _)| app.icon.clone())
    }

    pub(crate) fn first_control(&self) -> ElementId {
        match (&self.apps, self.listed().next()) {
            (_, Some((app, _))) => app_control(app),
            (OpenWithApps::Finding, None) => BACK.into(),
            (OpenWithApps::Found(found), None) if found.others.is_empty() => DEFAULT_APPS.into(),
            (OpenWithApps::Found(_), None) => OTHER_APPS.into(),
            (OpenWithApps::Failed(_), None) => TRY_AGAIN.into(),
        }
    }

    pub(crate) fn way_in(reached_menu: bool) -> ElementId {
        if reached_menu { OPEN_WITH } else { OTHER_APPS }.into()
    }

    fn title(&self) -> String {
        if self.others {
            "Other apps".into()
        } else {
            format!("Open {} with", self.subject)
        }
    }

    fn nothing_opens_them(&self, found: &FileApps) -> &'static str {
        match (self.files.len(), found.others.is_empty()) {
            (1, false) => {
                "No installed app opens this type of file. Choose from the other apps, or find one in Packages."
            }
            (1, true) => "No installed app opens this type of file. Find one in Packages.",
            (_, false) => {
                "No installed app opens all of these files. Choose from the other apps, or open fewer files at once."
            }
            (_, true) => "No installed app opens all of these files. Open fewer files at once.",
        }
    }
}

fn app_icon(app: &FileApp, p: UiPalette) -> AnyElement {
    let generic = move || p.icon(Icon::Application, p.text, ICON).into_any_element();
    match (Icon::base_app(&app.id), &app.icon) {
        (Some(symbol), _) => p.icon(symbol, p.text, ICON).into_any_element(),
        (None, Some(name)) => {
            let name = name.clone();
            img(move |w: &mut Window, cx: &mut App| w.use_asset::<AppIcon>(&name, cx))
                .size(px(ICON))
                .with_fallback(generic)
                .into_any_element()
        }
        (None, None) => generic(),
    }
}

fn message(id: &'static str, role: Role, text: String, p: UiPalette) -> Stateful<Div> {
    div()
        .id(id)
        .role(role)
        .aria_label(text.clone())
        .flex_shrink_0()
        .px(px(10.))
        .py(px(8.))
        .text_size(p.interface.px(TEXT_BODY))
        .text_color(rgb(p.muted))
        .child(text)
}

fn row(
    id: impl Into<ElementId>,
    name: SharedString,
    icon: AnyElement,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(name.clone())
        .border_2()
        .border_color(gpui::transparent_black())
        .map(|d| focus.track(id, d, p, cx))
        .min_h(p.grow(32.))
        .flex_shrink_0()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(p.canvas)))
        .text_size(p.interface.px(TEXT_BODY))
        .text_color(rgb(p.text))
        .child(div().size(px(ICON)).flex_none().child(icon))
        .child(div().flex_1().min_w_0().child(name))
}

pub(super) fn render(
    open_with: &OpenWith,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let title = open_with.title();
    let header = div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .pb(px(6.))
        .mb(px(6.))
        .border_b_1()
        .border_color(rgb(p.line))
        .child(
            icon_button(BACK, "Back", 28., p.icon(Icon::ChevronLeft, p.muted, 16.))
                .map(|d| focus.track(BACK, d, p, cx))
                .aria_keyshortcuts("Escape")
                .rounded(px(4.))
                .hover(move |s| s.bg(rgb(p.canvas)))
                .on_click(cx.listener(|this, _, w, cx| this.cancel_overlay(w, cx))),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(p.interface.px(TEXT_LABEL))
                .font_weight(p.interface.emphasis())
                .text_color(rgb(p.signal_fg()))
                .child(title.clone()),
        );
    let mut list = div()
        .id("open-with-apps")
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(focus.scroll())
        .flex()
        .flex_col()
        .gap(px(2.));
    match &open_with.apps {
        OpenWithApps::Finding => {
            list =
                list.child(message("open-with-finding", Role::Status, "Finding apps…".into(), p).min_h(p.grow(136.)));
        }
        OpenWithApps::Failed(error) => {
            focus.skip_label();
            list = list
                .child(message("open-with-failed", Role::Alert, error.clone(), p))
                .child(
                    row(
                        TRY_AGAIN,
                        "Try again".into(),
                        p.icon(Icon::Refresh, p.muted, ICON).into_any_element(),
                        focus,
                        p,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.find_apps(cx))),
                );
        }
        OpenWithApps::Found(found) => {
            if !open_with.others && open_with.listed().next().is_none() {
                focus.skip_label();
                list = list.child(message(
                    "open-with-none",
                    Role::Status,
                    open_with.nothing_opens_them(found).into(),
                    p,
                ));
            }
            for (app, default) in open_with.listed() {
                let chosen = app.clone();
                list = list.child(
                    row(
                        app_control(app),
                        app.name.clone().into(),
                        app_icon(app, p),
                        focus,
                        p,
                        cx,
                    )
                    .when(default, |row| {
                        row.aria_description("Default").child(
                            div()
                                .flex_none()
                                .text_size(p.interface.px(TEXT_SUPPORTING))
                                .text_color(rgb(p.muted))
                                .child("Default"),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.open_with(chosen.clone(), cx))),
                );
            }
            if !open_with.others {
                list = list
                    .child(menu::divider(focus, p))
                    .when(!found.others.is_empty(), |list| {
                        list.child(
                            row(
                                OTHER_APPS,
                                "Other apps…".into(),
                                p.icon(Icon::Apps, p.muted, ICON).into_any_element(),
                                focus,
                                p,
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.show_other_apps(cx))),
                        )
                    })
                    .child(
                        row(
                            DEFAULT_APPS,
                            "Change default apps…".into(),
                            p.icon(Icon::Settings, p.muted, ICON).into_any_element(),
                            focus,
                            p,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open_default_apps(cx))),
                    );
            }
        }
    }

    div()
        .id("open-with")
        .role(Role::Dialog)
        .aria_label(title)
        .p(px(6.))
        .rounded(px(6.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .flex()
        .flex_col()
        .child(header)
        .child(list)
}
