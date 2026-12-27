// SPDX-License-Identifier: MIT

use super::agent;
use super::layout::Layout;
use super::logo::logo;
use super::parts::{
    actions, fold, group_title, message, muted, numbers, page, panel, printed, prose, rule, stack, text,
};
use super::view::{MAIN, PACKAGE_ICON, View};
use crowbar_actions::snapshots::RESTORE_WAITS;
use crowbar_actions::software::INCOMPLETE_RESULTS;
use crowbar_ui::{Icon, bind_activate};
use crowbaros_software::model::act::{Act, Fold};
use crowbaros_software::model::agent::found;
use crowbaros_software::model::item::{AppItem, IconRef, State};
use crowbaros_software::model::job::JobView;
use crowbaros_software::model::page::{
    Button, Details, Fact, Head, Look, Missing, Panel, Sign, Within, open_button, page as page_of,
};
use crowbaros_software::model::shelf::Part;
use gpui::{AnyElement, App, Div, FontWeight, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb};

pub(super) const BACK: &str = "back";
pub(super) const DETAILS: &str = "details";
const FACT_NAMES: f32 = 132.;
const READING: &str = "Reading…";

pub(super) fn body(view: &View<'_>, item: &AppItem, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let shown = page_of(item, &view.opened.details, view.shelf);
    let incomplete = matches!(view.opened.details.ready(), Some(Details::Package(details))
        if details.package.incomplete || view.shelf.void_incomplete);
    let waits = match &shown.head {
        Head::Buttons(buttons) if view.shelf.online => buttons.first().and_then(|button| button.blocked.clone()),
        _ => None,
    };
    let at_the_end = match &shown.head {
        Head::Job(job) => Some(under_way(view, job, w, cx).into_any_element()),
        Head::Buttons(buttons) if buttons.is_empty() => None,
        Head::Buttons(buttons) => Some(choices(view, buttons, w, cx).into_any_element()),
    };
    let title = Title {
        name: &shown.name,
        is_technical: shown.is_technical,
        package: shown.package.as_deref(),
        line: &shown.line,
        icon: &shown.icon,
    };
    let about = (!shown.about.is_empty()).then(|| {
        let paragraphs = shown.about.into_iter().enumerate();
        prose(p).child(stack(10.).children(paragraphs.map(|(at, words)| text(("about", at), Role::Label, words))))
    });
    let recipe = shown.recipe.map(|recipe| {
        let is_open = view.opened.is_recipe_open;
        let focus = pen.focus("recipe", cx);
        let toggle = fold("recipe", &focus, "Recipe", is_open, p, w);
        stack(10.)
            .child(bind_activate(toggle, true, pen.does(Act::Fold(Fold::Recipe))))
            .when(is_open, |column| {
                column.child(
                    printed("recipe-text", p)
                        .role(Role::Label)
                        .aria_label(recipe.clone())
                        .child(recipe),
                )
            })
    });
    let unread = pen
        .unread(&view.shelf.packages, Part::Packages, w, cx)
        .filter(|_| item.state == State::NotKnown);
    let missing = unread.or_else(|| {
        shown.missing.map(|missing| {
            div().child(match missing {
                Missing::Reading => muted("page-state", Role::Status, READING, p),
                Missing::Failed(why) => muted("page-state", Role::Alert, why, p),
            })
        })
    });
    let panels: Vec<_> = shown.panels.into_iter().enumerate().collect();
    let panels = panels.into_iter().map(|(at, panel)| said(view, at, panel, w, cx));
    let panels: Vec<_> = panels.collect();
    let found = found(item).map(|found| agent::found(view, found, w, cx));
    page()
        .child(top(view, &title, at_the_end, w, cx))
        .when(incomplete, |page| {
            page.child(muted("incomplete", Role::Status, INCOMPLETE_RESULTS, p))
        })
        .children(
            waits
                .filter(|why| why != RESTORE_WAITS)
                .map(|why| pen.quiet("page-waits", Role::Status, why)),
        )
        .children(panels)
        .children(found)
        .children(about)
        .when(!shown.facts.is_empty(), |page| page.child(facts(view, shown.facts)))
        .children(shown.within.map(|within| apps_in_it(view, within, w, cx)))
        .children(missing)
        .children(recipe)
}

pub(super) struct Title<'a> {
    pub(super) name: &'a str,
    pub(super) is_technical: bool,
    pub(super) package: Option<&'a str>,
    pub(super) line: &'a str,
    pub(super) icon: &'a IconRef,
}

pub(super) fn back(view: &View<'_>, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let focus = pen.focus(BACK, cx);
    let back = div()
        .id(BACK)
        .role(Role::Button)
        .aria_label(format!("Back to {}", view.back))
        .aria_keyshortcuts("Alt+Left")
        .track_focus(&focus)
        .self_start()
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .cursor_pointer()
        .font_weight(p.interface.emphasis())
        .text_color(rgb(p.muted))
        .hover(move |back| back.text_color(rgb(p.text)))
        .child(p.icon(Icon::ChevronLeft, p.muted, 14.).flex_none())
        .child(SharedString::from(view.back.to_owned()));
    bind_activate(super::parts::marked(back, &focus, p, w), true, pen.does(Act::Back))
}

pub(super) fn absent(view: &View<'_>, name: &str, w: &Window, cx: &mut App) -> Div {
    let title = view.pen.title(format!("{name} isn't here"), w, cx);
    page().child(back(view, w, cx)).child(title)
}

pub(super) fn unread(view: &View<'_>, w: &Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let packages = pen.unread(&view.shelf.packages, Part::Packages, w, cx);
    let of_void = pen.unread(&view.shelf.full_index(), Part::Void, w, cx);
    page().child(back(view, w, cx)).children(of_void).children(packages)
}

pub(super) fn top(view: &View<'_>, title: &Title<'_>, end: Option<AnyElement>, w: &mut Window, cx: &mut App) -> Div {
    let p = view.pen.p;
    let is_compact = view.layout == Layout::Compact;
    let name = view
        .pen
        .title(title.name.to_owned(), w, cx)
        .when(title.is_technical, |name| {
            name.font(p.mono.font()).font_weight(FontWeight::BOLD)
        });
    let package = title.package.map(|package| {
        muted("package-name", Role::Label, package.to_owned(), p)
            .min_w_0()
            .max_w_full()
            .font(p.mono.font())
            .text_size(p.mono.px(13.))
    });
    let who = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(20.))
        .child(logo(title.icon, 72., p, w, cx))
        .child(
            stack(4.)
                .flex_1()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(px(10.))
                        .child(name.min_w_0().max_w_full())
                        .children(package),
                )
                .child(muted("page-line", Role::Label, title.line.to_owned(), p)),
        );
    let head = if is_compact {
        stack(20.).child(who.flex_none())
    } else {
        div().flex().items_center().gap(px(20.)).child(who)
    };
    stack(28.).child(back(view, w, cx)).child(head.children(end))
}

fn choices(view: &View<'_>, buttons: &[Button], w: &Window, cx: &mut App) -> Div {
    let drawn: Vec<_> = buttons
        .iter()
        .map(|button| {
            let id = if button.look == Look::Primary {
                MAIN.to_owned()
            } else {
                format!("action-{}", button.label)
            };
            view.pen
                .button(&id, button, w, cx)
                .when(view.layout == Layout::Compact, gpui::Styled::flex_1)
        })
        .collect();
    actions().flex_none().children(drawn)
}

pub(super) fn under_way(view: &View<'_>, job: &JobView, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let focus = pen.focus(MAIN, cx);
    let percent = job.percent.map(|percent| {
        numbers(div())
            .flex_none()
            .text_color(rgb(p.muted))
            .child(format!("{percent}%"))
    });
    let shown = div()
        .id("job")
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.))
        .min_w(p.grow(122.))
        .when(view.layout == Layout::Compact, |shown| {
            shown.w(p.grow(300.)).max_w_full()
        })
        .child(
            div()
                .flex()
                .justify_between()
                .gap(px(12.))
                .child(pen.stage(job.stage))
                .children(percent),
        )
        .children(pen.percent_bar("job-progress", job.title(), job.percent));
    if job.can_stop {
        let cancel = pen
            .link(MAIN, "Cancel", format!("Cancel {}", job.title()), Act::Cancel, w, cx)
            .self_start()
            .text_size(p.interface.px(12.))
            .min_h(px(18.));
        shown.child(cancel)
    } else {
        super::parts::marked(
            shown
                .role(Role::Group)
                .aria_label(job.title())
                .rounded(px(4.))
                .track_focus(&focus),
            &focus,
            p,
            w,
        )
    }
}

pub(super) fn said(view: &View<'_>, at: usize, shown: Panel, w: &Window, cx: &mut App) -> Div {
    let shown = if view.shelf.goes_back {
        shown.beside_the_restore()
    } else {
        shown
    };
    let pen = view.pen;
    let p = pen.p;
    let (icon, ink, role) = match shown.sign {
        Sign::Alert => (Icon::Info, p.danger, Role::Alert),
        Sign::Done => (Icon::Check, p.success, Role::Status),
        Sign::Note => (Icon::FileText, p.muted, Role::Label),
    };
    let spoken = shown.in_a_line();
    let button = shown.button.map(|button| {
        actions()
            .justify_end()
            .child(pen.button(&format!("panel-action-{at}"), &button, w, cx))
    });
    let printed = shown.printed.map(|all| details(view, all, w, cx));
    let is_told = shown.sign != Sign::Note;
    let title = text(("panel-title", at), Role::Heading, shown.title);
    let (title, words) = if shown.words.is_empty() {
        (title.role(role).aria_label(spoken), None)
    } else {
        let words = text(("panel-words", at), role, shown.words);
        (title, Some(words.when(is_told, |words| words.aria_label(spoken))))
    };
    panel(p)
        .child(message((icon, ink, 24.), title, words, p))
        .when(!shown.facts.is_empty(), |panel| {
            panel.child(fact_rows(view, "panel-fact", shown.facts))
        })
        .children(printed)
        .children(button)
}

fn details(view: &View<'_>, all: String, w: &Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let is_open = view.opened.are_details_open;
    let focus = pen.focus(DETAILS, cx);
    let toggle = fold(DETAILS, &focus, "Details", is_open, p, w);
    let toggle = bind_activate(toggle, true, pen.does(Act::Fold(Fold::Details)));
    stack(10.).child(toggle).when(is_open, |column| {
        column.child(
            printed("job-printed", p)
                .bg(rgb(p.canvas))
                .role(Role::Label)
                .aria_label(all.clone())
                .child(all),
        )
    })
}

fn apps_in_it(view: &View<'_>, within: Within, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let apps = within.apps.into_iter().enumerate().map(|(at, app)| {
        let said: Vec<&str> = [app.name.as_str(), app.line.as_str()]
            .into_iter()
            .filter(|words| !words.is_empty())
            .collect();
        let open = open_button(&app).map(|open| pen.small(&format!("open-{at}"), &open, w, cx));
        div()
            .id(("in-it", at))
            .role(Role::ListItem)
            .aria_label(said.join(", "))
            .min_w_0()
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(logo(&app.icon, PACKAGE_ICON, p, w, cx))
            .child(
                stack(0.)
                    .flex_1()
                    .child(div().font_weight(p.interface.emphasis()).child(app.name))
                    .when(!app.line.is_empty(), |words| {
                        words.child(
                            div()
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(app.line),
                        )
                    }),
            )
            .children(open)
    });
    let apps: Vec<_> = apps.collect();
    stack(8.)
        .pt(px(20.))
        .border_t_1()
        .border_color(rgb(rule(p)))
        .child(group_title("apps-in-it", within.title, p))
        .child(
            div()
                .id("in-it")
                .role(Role::List)
                .aria_label(within.title)
                .grid()
                .grid_cols(view.layout.columns(p, w))
                .gap_x(px(24.))
                .children(apps),
        )
}

fn facts(view: &View<'_>, facts: Vec<Fact>) -> Div {
    fact_rows(view, "fact", facts)
        .pt(px(20.))
        .border_t_1()
        .border_color(rgb(rule(view.pen.p)))
}

fn fact_rows(view: &View<'_>, of: &'static str, facts: Vec<Fact>) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let is_compact = view.layout == Layout::Compact;
    stack(if is_compact { 12. } else { 10. }).children(facts.into_iter().map(|fact| {
        let spoken: Vec<&str> = [Some(fact.value.as_str()), fact.small.as_deref(), fact.names.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let name = format!("{}: {}", fact.label, spoken.join(". "));
        let label = div().text_color(rgb(p.muted)).child(fact.label);
        let value = div()
            .flex_1()
            .min_w_0()
            .child(numbers(div()).child(fact.value))
            .children(fact.small.map(|small| {
                numbers(div())
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(small)
            }))
            .children(fact.names.map(|names| {
                div()
                    .font(p.mono.font())
                    .text_size(p.mono.px(11.))
                    .text_color(rgb(p.muted))
                    .child(names)
            }));
        let row = div()
            .id(SharedString::from(format!("{of}-{}", fact.label)))
            .role(Role::Group)
            .aria_label(name)
            .flex();
        if is_compact {
            row.flex_col().gap(px(2.)).child(label).child(value.flex_none())
        } else {
            row.gap(px(20.))
                .child(label.flex_none().w(p.grow(FACT_NAMES)))
                .child(value)
        }
    }))
}
