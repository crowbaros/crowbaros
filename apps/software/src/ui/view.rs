// SPDX-License-Identifier: MIT

use super::layout::Layout;
use super::logo::logo;
use super::parts::{
    beside_a_line, heading, held, is_marked, link, marked, muted, numbers, progress, small, small_button, stack,
};
use crowbar_ui::{ButtonLabel, ButtonVariant, FocusPool, Icon, UiPalette, action_button, bind_activate};
use crowbaros_software::model::act::{Act, Route};
use crowbaros_software::model::agent::Asked;
use crowbaros_software::model::item::AppItem;
use crowbaros_software::model::job::JobView;
use crowbaros_software::model::page::{Button, Details, Look, RowEnd, row_end};
use crowbaros_software::model::search::LOOKING;
use crowbaros_software::model::shelf::{Loaded, Part, Shelf};
use crowbaros_software::model::system::READING;
use gpui::{
    AnyElement, App, Div, FocusHandle, Role, ScrollHandle, SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) type Tell = Rc<dyn Fn(Act, &mut Window, &mut App)>;

pub(super) const MAIN: &str = "main-action";
pub(super) const TITLE: &str = "page-title";
pub(super) const BESIDE_THE_APP: &str = "the package beside the app";
pub(super) const PACKAGE_ICON: f32 = 28.;
pub(super) const HOST: &str = "host in a row";
const BEFORE_THE_NAME: f32 = 1000.;

#[derive(Clone)]
pub(super) struct Pen {
    pub(super) p: UiPalette,
    pub(super) agent: u32,
    tell: Tell,
    focus: Rc<RefCell<FocusPool<String>>>,
}

pub(super) struct View<'a> {
    pub(super) pen: &'a Pen,
    pub(super) shelf: &'a Shelf,
    pub(super) opened: &'a Opened,
    pub(super) layout: Layout,
    pub(super) back: &'a str,
    pub(super) scroll: &'a ScrollHandle,
    pub(super) tabs: &'a ScrollHandle,
    pub(super) held: &'a RefCell<Option<(usize, String)>>,
}

pub(super) struct Opened {
    pub(super) details: Loaded<Details>,
    pub(super) is_read: bool,
    pub(super) query: String,
    pub(super) shown: usize,
    pub(super) is_trash_ticked: bool,
    pub(super) is_recipe_open: bool,
    pub(super) are_details_open: bool,
    pub(super) are_pages_open: bool,
    pub(super) asked: HashMap<String, Asked>,
}

pub(super) struct Named {
    pub(super) key: String,
    pub(super) mark: Div,
    pub(super) title: Div,
    pub(super) name: String,
    pub(super) line: String,
    pub(super) wraps: bool,
    pub(super) opens: Act,
}

impl Pen {
    pub(super) fn new(p: UiPalette, agent: u32, tell: Tell) -> Self {
        Self {
            p,
            agent,
            tell,
            focus: Rc::default(),
        }
    }

    pub(super) fn focus(&self, id: &str, cx: &mut App) -> FocusHandle {
        self.focus.borrow_mut().handle(id.to_owned(), cx)
    }

    pub(super) fn does(&self, act: Act) -> impl Fn(&mut Window, &mut App) + use<> {
        let tell = self.tell.clone();
        move |w, cx| tell(act.clone(), w, cx)
    }

    pub(super) fn button(&self, id: &str, button: &Button, w: &Window, cx: &mut App) -> Stateful<Div> {
        self.labelled(id, button.label.clone().into(), button, w, cx)
    }

    pub(super) fn marked_button(
        &self,
        id: &str,
        icon: Icon,
        button: &Button,
        w: &Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let label = ButtonLabel::leading(icon, button.label.clone());
        self.labelled(id, label, button, w, cx)
    }

    fn labelled(&self, id: &str, label: ButtonLabel, button: &Button, w: &Window, cx: &mut App) -> Stateful<Div> {
        let enabled = button.blocked.is_none();
        let focus = self.focus(id, cx);
        let is_focused = focus.is_focused(w);
        let focus = held(focus, enabled, w);
        let drawn = action_button(
            SharedString::from(id.to_owned()),
            focus.as_ref(),
            label,
            self.p,
            w,
            match button.look {
                Look::Primary => ButtonVariant::Primary,
                Look::Plain => ButtonVariant::Secondary,
                Look::Quiet => ButtonVariant::Ghost,
            },
            enabled,
            self.does(button.act.clone()),
        )
        .flex_none()
        .whitespace_nowrap()
        .aria_label(button.name.clone())
        .when_some(
            button.blocked.clone(),
            gpui::StatefulInteractiveElement::aria_description,
        );
        crowbar_ui::scroll::target(drawn, is_focused)
    }

    pub(super) fn small(&self, id: &str, button: &Button, w: &Window, cx: &mut App) -> Stateful<Div> {
        let is_focused = self.focus(id, cx).is_focused(w);
        small_button(self.button(id, button, w, cx), is_focused, self.p)
    }

    pub(super) fn is_in_row(&self, key: &str, w: &Window, cx: &mut App) -> bool {
        ["page", "remove", "act"]
            .iter()
            .any(|stop| self.focus(&format!("{stop}-{key}"), cx).is_focused(w))
    }

    pub(super) fn unread<T>(&self, read: &Loaded<T>, part: Part, w: &Window, cx: &mut App) -> Option<Div> {
        let (reading, id) = match part {
            Part::Void => (LOOKING, "unread-void"),
            _ => (READING, "unread-packages"),
        };
        match read {
            Loaded::Ready(_) => None,
            Loaded::Loading => Some(stack(8.).child(muted(id, Role::Status, reading, self.p))),
            Loaded::Failed(why) => {
                let again = Self::plain("Try again", Act::Retry(part));
                Some(
                    stack(12.)
                        .items_start()
                        .child(muted(id, Role::Alert, why.clone(), self.p))
                        .child(self.button(&format!("{id}-again"), &again, w, cx)),
                )
            }
        }
    }

    pub(super) fn plain(label: &str, act: Act) -> Button {
        Button {
            label: label.into(),
            name: label.into(),
            act,
            look: Look::Plain,
            blocked: None,
        }
    }

    pub(super) fn link(
        &self,
        id: &str,
        words: &str,
        name: impl Into<SharedString>,
        act: Act,
        w: &Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let focus = self.focus(id, cx);
        let link = link(
            SharedString::from(id.to_owned()),
            &focus,
            words.to_owned(),
            name,
            true,
            self.p,
            w,
        );
        bind_activate(link, true, self.does(act))
    }

    pub(super) fn ask(&self, id: &str, button: Button, w: &Window, cx: &mut App) -> Stateful<Div> {
        let enabled = button.blocked.is_none();
        let id = SharedString::from(id.to_owned());
        let focus = self.focus(&id, cx).tab_stop(enabled);
        let ask = link(id, &focus, button.label, button.name, enabled, self.p, w)
            .when_some(button.blocked, gpui::StatefulInteractiveElement::aria_description);
        bind_activate(ask, enabled, self.does(button.act))
    }

    pub(super) fn title(&self, words: impl Into<SharedString>, w: &Window, cx: &mut App) -> Stateful<Div> {
        let focus = self.focus(TITLE, cx).tab_stop(false);
        let title = heading(TITLE, words, self.p).track_focus(&focus);
        marked(title, &focus, self.p, w).when(is_marked(&focus, w), |title| {
            title.self_start().max_w_full().rounded(px(4.))
        })
    }

    pub(super) fn page_title(
        &self,
        layout: Layout,
        words: impl Into<SharedString>,
        w: &Window,
        cx: &mut App,
    ) -> Option<Stateful<Div>> {
        (layout == Layout::Sidebar).then(|| self.title(words, w, cx))
    }

    pub(super) fn named(&self, row: Named, layout: Layout, w: &Window, cx: &mut App) -> Stateful<Div> {
        let p = self.p;
        let Named {
            key,
            mark,
            title,
            name,
            line,
            wraps,
            opens,
        } = row;
        let id = format!("page-{key}");
        let focus = self.focus(&id, cx);
        let named = div()
            .id(SharedString::from(id))
            .role(Role::Link)
            .aria_label(name)
            .track_focus(&focus)
            .cursor_pointer()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(12.))
            .rounded(px(crowbar_ui::RADIUS_CONTROL))
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title.truncate().font_weight(p.interface.emphasis()))
                    .child(
                        numbers(div())
                            .when(wraps, |line| line.debug_selector(|| HOST.into()))
                            .when(layout == Layout::Sidebar && !wraps, gpui::Styled::truncate)
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .child(line),
                    ),
            );
        bind_activate(marked(named, &focus, p, w), true, self.does(opens))
    }

    pub(super) fn app(
        &self,
        app: &AppItem,
        tag: Option<&'static str>,
        line: String,
        layout: Layout,
        w: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let row = Named {
            key: app.id.key(),
            mark: logo(&app.icon, 36., self.p, w, cx),
            title: self.titled(app, tag),
            name: app.full_name(),
            line,
            wraps: app.names_its_host(),
            opens: Act::Go(Route::Item(app.id.clone())),
        };
        self.named(row, layout, w, cx)
    }

    fn titled(&self, app: &AppItem, tag: Option<&'static str>) -> Div {
        let tag = tag.map(|tag| {
            div()
                .min_w_0()
                .flex_shrink(BEFORE_THE_NAME)
                .pl(px(6.))
                .truncate()
                .text_size(self.p.interface.px(12.))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(rgb(self.p.muted))
                .child(tag)
        });
        let mono = self.p.mono;
        let package = app.package().map(|package| {
            div()
                .flex_none()
                .max_w_full()
                .pl(px(6.))
                .truncate()
                .debug_selector(|| BESIDE_THE_APP.into())
                .font(mono.font())
                .text_size(mono.px(11.))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(rgb(self.p.muted))
                .child(package.to_owned())
        });
        let name = div()
            .min_w_0()
            .truncate()
            .when(app.is_technical(), |name| {
                name.font(mono.font())
                    .text_size(mono.px(12.))
                    .font_weight(self.p.interface.emphasis())
            })
            .child(app.name.clone());
        div()
            .flex()
            .items_baseline()
            .child(name)
            .children(package)
            .children(tag)
    }

    pub(super) fn package(&self, package: &AppItem, layout: Layout, w: &mut Window, cx: &mut App) -> Stateful<Div> {
        let row = Named {
            key: package.id.key(),
            mark: logo(&package.icon, PACKAGE_ICON, self.p, w, cx),
            title: self.titled(package, None),
            name: package.full_name(),
            line: package.line.clone(),
            wraps: false,
            opens: Act::Go(Route::Item(package.id.clone())),
        };
        self.named(row, layout, w, cx)
    }

    pub(super) fn row(&self, key: &str, name: String) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!("row-{key}")))
            .role(Role::Group)
            .aria_label(name)
            .min_w_0()
            .min_h(self.p.grow(56.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
    }

    pub(super) fn row_end(&self, key: &str, end: RowEnd, shelf: &Shelf, w: &Window, cx: &mut App) -> AnyElement {
        let id = format!("act-{key}");
        let (percent, words) = match end {
            RowEnd::Button(button) => return self.small(&id, &button, w, cx).into_any_element(),
            RowEnd::Installed => return self.aside("Installed").into_any_element(),
            RowEnd::Nothing => return div().into_any_element(),
            RowEnd::Percent(percent) => (Some(percent), format!("{percent}%")),
            RowEnd::Working => (None, shelf.under_way().map_or("", |job| job.stage).to_owned()),
        };
        let focus = self.focus(&id, cx);
        let title = shelf.under_way().map_or_default(JobView::title);
        let shown = numbers(div())
            .id(SharedString::from(id))
            .role(Role::ProgressIndicator)
            .aria_label(title)
            .when_some(percent, |shown, percent| shown.aria_numeric_value(f64::from(percent)))
            .track_focus(&focus)
            .flex_none()
            .px(px(4.))
            .rounded(px(4.))
            .text_size(self.p.interface.px(12.))
            .text_color(rgb(self.p.muted))
            .child(words);
        marked(shown, &focus, self.p, w).into_any_element()
    }

    pub(super) fn app_row(&self, app: &AppItem, view: &View<'_>, w: &mut Window, cx: &mut App) -> Stateful<Div> {
        let p = self.p;
        let key = app.id.key();
        let end = row_end(app, view.shelf);
        self.row(&key, app.spoken())
            .child(self.app(app, app.tag(), app.line.clone(), view.layout, w, cx))
            .child(self.row_end(&key, end, view.shelf, w, cx))
            .mx(px(-8.))
            .px(px(8.))
            .rounded(px(crowbar_ui::RADIUS_CONTROL))
            .hover(move |row| row.bg(rgb(crowbar_ui::crowbar_theme::mix(p.canvas, p.surface, 0.62))))
    }

    pub(super) fn percent_bar(&self, id: &'static str, name: String, percent: Option<u8>) -> Option<Stateful<Div>> {
        percent.map(|percent| progress(id, name, f64::from(percent), 100., self.p))
    }

    pub(super) fn stage(&self, words: &'static str) -> Stateful<Div> {
        super::parts::text("job-stage", Role::Status, words).font_weight(self.p.interface.emphasis())
    }

    pub(super) fn aside(&self, words: impl Into<SharedString>) -> Div {
        numbers(div())
            .flex_none()
            .text_size(self.p.interface.px(12.))
            .text_color(rgb(self.p.muted))
            .child(words.into())
    }

    pub(super) fn quiet(&self, id: &'static str, role: Role, words: impl Into<SharedString>) -> Stateful<Div> {
        small(id, role, words, self.p)
    }

    pub(super) fn tick(&self, is_ticked: bool, focus: &FocusHandle, w: &Window) -> Div {
        let p = self.p;
        let edge = if is_ticked { p.accent } else { p.line };
        let tick = div()
            .flex_none()
            .size(px(18.))
            .mt(beside_a_line(p))
            .rounded(px(5.))
            .border_2()
            .border_color(rgb(edge))
            .bg(if is_ticked { rgb(p.accent) } else { rgb(p.canvas) })
            .flex()
            .items_center()
            .justify_center()
            .when(is_ticked, |tick| {
                tick.child(p.icon(crowbar_ui::Icon::Check, p.on_accent, 12.))
            });
        if super::parts::is_marked(focus, w) {
            crowbar_ui::compact::focus_ring(tick, p)
        } else {
            tick
        }
    }
}
