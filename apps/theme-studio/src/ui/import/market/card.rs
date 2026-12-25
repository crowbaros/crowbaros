// SPDX-License-Identifier: MIT

use super::{Action, Command, Grid, Key, Studio, market, page};
use crate::ui::controls::{RADIUS, quiet, ringed};
use crowbar_ui::{Icon, UiPalette, bind_activate, compact, styled_desktop_scene};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

pub(super) const CAPTION: f32 = 46.;
pub(super) const LINE: f32 = 48.;
const CARD: &str = "market-card";

pub(super) fn view(
    s: &mut Studio,
    place: usize,
    grid: Grid,
    w: &mut Window,
    cx: &mut Context<Studio>,
) -> Option<Stateful<Div>> {
    let p = s.palette;
    let listed = market(s)?.theme(place)?;
    let theme = listed.clone();
    let kept = s.library.credited(&theme).is_some();
    let page = page(s)?;
    let fetched = page.holds(theme.slug());
    let waits = page.is_fetching();
    let stop = market(s)?.at == place && !waits;
    let tile = market(s)?
        .pictures
        .as_ref()
        .and_then(|pictures| pictures.tile(&theme.preview(), !s.reduced_motion, w));
    let covered = tile.as_ref().is_some_and(|(_, shown)| *shown >= 1.);
    let scene = (!covered).then(|| {
        let colors = UiPalette::from_colors(listed.colors(), listed.appearance().is_dark());
        styled_desktop_scene(
            None,
            colors,
            f32::from(grid.picture.width),
            colors.surface_style(s.style),
        )
    });
    let focus = s
        .controls
        .handle(Key::ImportStep(Command::Card(place)), cx)
        .tab_stop(stop);
    let focused = ringed(&focus, w);
    let tone = theme.appearance().label();
    let mark = if kept {
        Some("In your library")
    } else if theme.featured() {
        Some("Featured")
    } else {
        None
    };
    let facts = [Some(theme.author()), Some(tone), mark];
    let facts = facts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let tip = format!("{} · {facts}", theme.name());
    let picture = div()
        .relative()
        .w(grid.picture.width)
        .h(grid.picture.height)
        .flex_none()
        .children(scene)
        .children(tile.map(|(image, shown)| {
            img(image)
                .absolute()
                .inset_0()
                .size_full()
                .rounded(px(RADIUS))
                .object_fit(ObjectFit::Cover)
                .opacity(shown)
        }))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS))
                .map(|d| if fetched { d.border_2() } else { d.border_1() })
                .border_color(if fetched {
                    rgb(compact::signal(p))
                } else {
                    rgba((p.text << 8) | 0x24)
                }),
        );
    let name = div()
        .when(!waits, |d| d.group_hover(CARD, Styled::underline))
        .flex()
        .items_center()
        .gap(px(6.))
        .h(p.grow(20.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(p.interface.emphasis())
                .child(theme.name().to_owned()),
        )
        .when(kept, |d| {
            d.child(p.icon(Icon::Check, compact::signal(p), 16.).flex_none())
        });
    let about = div()
        .flex()
        .child(quiet(p, theme.author().to_owned()).min_w_0().truncate())
        .child(quiet(p, format!(" · {tone}")).flex_none().whitespace_nowrap())
        .child(div().flex_1().min_w(px(12.)))
        .when(grid.width >= p.text_size().grow(200.) && !grid.inline, |d| {
            d.children(mark.map(|mark| quiet(p, mark).flex_none()))
        });
    let studio = cx.weak_entity();
    let card = div()
        .id((CARD, place))
        .group(CARD)
        .role(Role::Button)
        .aria_label(format!("{} {}", if kept { "Open" } else { "Import" }, theme.name()))
        .aria_value(facts)
        .aria_disabled(waits)
        .track_focus(&focus)
        .w(px(grid.width))
        .flex_none()
        .rounded(px(RADIUS + 2.))
        .when(!waits, Styled::cursor_pointer)
        .when(waits && !fetched, |d| d.opacity(0.4))
        .when(focused, |d| compact::focus_ring(d, p))
        .when(grid.inline, |d| d.flex().items_center().gap(px(10.)))
        .child(picture)
        .child(
            div()
                .flex()
                .flex_col()
                .px(px(2.))
                .map(|d| {
                    if grid.inline {
                        d.flex_1().min_w_0()
                    } else {
                        d.pt(px(6.))
                    }
                })
                .child(name)
                .child(about),
        )
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
    Some(bind_activate(card, !waits, move |w, cx| {
        let _ = studio.update(cx, |s, cx| {
            s.execute(Action::ImportStep(Command::Card(place)), w, cx);
        });
    }))
}
