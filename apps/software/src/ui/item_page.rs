// SPDX-License-Identifier: MIT

use super::layout::Layout;
use super::logo::logo;
use super::parts::{actions, fold, heading, message, muted, numbers, page, panel, printed, prose, rule, stack, text};
use super::view::{MAIN, View};
use crowbar_ui::{Icon, bind_activate};
use crowbaros_software::model::act::{Act, Fold};
use crowbaros_software::model::item::{AppItem, IconRef};
use crowbaros_software::model::job::JobView;
use crowbaros_software::model::page::{Button, Fact, Head, Missing, Panel, page as page_of};
use gpui::{AnyElement, App, Div, FontWeight, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb};

const FACT_NAMES: f32 = 132.;
const READING: &str = "Reading…";

pub(super) fn body(view: &View<'_>, item: &AppItem, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let shown = page_of(item, &view.opened.details, view.shelf);
    let waits = match &shown.head {
        Head::Buttons(buttons) if view.shelf.online => buttons.first().and_then(|button| button.blocked.clone()),
        _ => None,
    };
    let at_the_end = match &shown.head {
        Head::Job(job) => under_way(view, job, w, cx).into_any_element(),
        Head::Buttons(buttons) => choices(view, buttons, w, cx).into_any_element(),
    };
    let title = Title {
        name: &shown.name,
        is_technical: shown.is_technical,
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
    let missing = shown.missing.map(|missing| match missing {
        Missing::Reading => muted("page-state", Role::Status, READING, p),
        Missing::Failed(why) => muted("page-state", Role::Alert, why, p),
    });
    page()
        .child(top(view, &title, Some(at_the_end), w, cx))
        .children(waits.map(|why| pen.quiet("page-waits", Role::Status, why)))
        .children(shown.panel.map(|panel| said(view, panel, w, cx)))
        .children(about)
        .when(!shown.facts.is_empty(), |page| page.child(facts(view, shown.facts)))
        .children(missing)
        .children(recipe)
}

pub(super) struct Title<'a> {
    pub(super) name: &'a str,
    pub(super) is_technical: bool,
    pub(super) line: &'a str,
    pub(super) icon: &'a IconRef,
}

pub(super) fn top(view: &View<'_>, title: &Title<'_>, end: Option<AnyElement>, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let is_compact = view.layout == Layout::Compact;
    let focus = pen.focus("back", cx);
    let back = div()
        .id("back")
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
    let back = bind_activate(super::parts::marked(back, &focus, p, w), true, pen.does(Act::Back));
    let name = heading("page-title", title.name.to_owned(), p).when(title.is_technical, |name| {
        name.font(p.mono.font()).font_weight(FontWeight::BOLD)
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
                .child(name)
                .child(muted("page-line", Role::Label, title.line.to_owned(), p)),
        );
    let head = if is_compact {
        stack(20.).child(who.flex_none())
    } else {
        div().flex().items_center().gap(px(20.)).child(who)
    };
    stack(28.).child(back).child(head.children(end))
}

fn choices(view: &View<'_>, buttons: &[Button], w: &Window, cx: &mut App) -> Div {
    let drawn: Vec<_> = buttons
        .iter()
        .enumerate()
        .map(|(at, button)| {
            let id = if at == 0 {
                MAIN.to_owned()
            } else {
                format!("action-{at}")
            };
            view.pen
                .button(&id, button, w, cx)
                .when(view.layout == Layout::Compact, gpui::Styled::flex_1)
        })
        .collect();
    actions().flex_none().children(drawn)
}

fn under_way(view: &View<'_>, job: &JobView, w: &Window, cx: &mut App) -> Stateful<Div> {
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

fn said(view: &View<'_>, shown: Panel, w: &Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let (icon, ink, role) = if shown.is_alert {
        (Icon::Info, p.danger, Role::Alert)
    } else {
        (Icon::FileText, p.muted, Role::Label)
    };
    let button = shown.button.map(|button| {
        actions()
            .justify_end()
            .child(pen.button("panel-action", &button, w, cx))
    });
    panel(p)
        .child(message(
            (icon, ink, 24.),
            text("panel-title", Role::Heading, shown.title),
            text("panel-words", role, shown.words),
            p,
        ))
        .children(button)
}

fn facts(view: &View<'_>, facts: Vec<Fact>) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let is_compact = view.layout == Layout::Compact;
    stack(if is_compact { 12. } else { 10. })
        .pt(px(20.))
        .border_t_1()
        .border_color(rgb(rule(p)))
        .children(facts.into_iter().map(|fact| {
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
                    div()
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
                .id(SharedString::from(format!("fact-{}", fact.label)))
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
