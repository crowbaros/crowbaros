// SPDX-License-Identifier: MIT

use super::layout::Layout;
use super::parts::rule;
use super::view::View;
use crowbar_ui::compact::{TextTab, text_tab, text_tabs};
use crowbar_ui::scroll;
use crowbaros_software::model::act::Act;
use gpui::{App, Div, ElementId, KeyDownEvent, Window, div, prelude::*, px, rgb};

const LABEL_INSET: f32 = 4.;

pub(super) fn tabs(
    view: &View<'_>,
    name: &'static str,
    choices: Vec<(String, bool, Act)>,
    w: &Window,
    cx: &mut App,
) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let compact = view.layout == Layout::Compact;
    let mut handles = Vec::new();
    let mut acts = Vec::new();
    let mut drawn = Vec::new();
    for (at, (label, selected, act)) in choices.into_iter().enumerate() {
        let focus = pen.focus(&format!("{name}-{at}"), cx).tab_stop(selected);
        let tab = TextTab {
            id: ElementId::from((name, at)),
            label: label.into(),
            selected,
            focus: &focus,
        };
        let open = pen.does(act.clone());
        let tab = text_tab(tab, compact, p, w, move |_, w, cx| open(w, cx));
        drawn.push(scroll::target(tab, focus.is_focused(w)));
        handles.push(focus);
        acts.push(act);
    }
    let tell = pen.clone();
    let in_view = view.tabs.clone();
    let row = text_tabs(name, name, compact)
        .size_full()
        .gap(px(20. - 2. * LABEL_INSET))
        .pl(px(LABEL_INSET))
        .pb(px(1.))
        .overflow_x_scroll()
        .track_scroll(view.tabs)
        .on_key_down(move |event: &KeyDownEvent, w, cx| {
            let Some(at) = handles.iter().position(|handle| handle.is_focused(w)) else {
                return;
            };
            let to = match event.keystroke.key.as_str() {
                _ if event.keystroke.modifiers.modified() => return,
                "left" => (at + handles.len() - 1) % handles.len(),
                "right" => (at + 1) % handles.len(),
                "home" => 0,
                "end" => handles.len() - 1,
                _ => return,
            };
            cx.stop_propagation();
            w.focus(&handles[to], cx);
            in_view.scroll_to_item(to);
            tell.does(acts[to].clone())(w, cx);
        })
        .children(drawn);
    div()
        .relative()
        .h(p.grow(37.))
        .ml(px(-2. * LABEL_INSET))
        .child(
            div()
                .absolute()
                .bottom_0()
                .left(px(2. * LABEL_INSET))
                .right_0()
                .h(px(1.))
                .bg(rgb(rule(p))),
        )
        .child(row)
}
