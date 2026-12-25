// SPDX-License-Identifier: MIT
//! How the cards are drawn: one layer at the top right, under the bar, that
//! takes no keyboard, sized to the cards it holds so it covers nothing else.
//! Plain text on the canvas with a one-pixel line, as the volume pill is,
//! and up to two buttons, with no shadow, blur, or motion. It moves left of the Agent's surface
//! while that is up, so it never covers it.

use crowbar_ui::Icon;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::notifications::{Card, Hide, Place};
use crate::{
    model::Model,
    ui::{NOTIFICATIONS_LAYER, layer, layer_display_size, with_margin},
};
use crowbar_protocol::notifications::{CardAction, CloseReason, MAX_APP_NAME, ToShell, clean_text};

mod layout;

use crate::theme::Palette;
use crowbar_ui::compact::signal;
use layout::{
    APP_LINE, BODY_LINE, BODY_SIZE, BUTTON_SIZE, EDGE, Layout, Lines, PAD_X, SUMMARY_LINE, SUMMARY_SIZE, WIDTH,
    button_height,
};

/// How wide the drawer is and how wide its display, while the drawer is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Beside {
    pub(crate) drawer: f32,
    pub(crate) display: f32,
}

pub(crate) struct CardsView {
    model: Entity<Model>,
    layout: Layout,
}

fn source(card: &Card, layout: &Layout, p: Palette) -> Div {
    let name = if card.app.trim().is_empty() {
        "Notification"
    } else {
        card.app.as_str()
    };
    let compact = layout.inline || layout.pad_x < PAD_X;
    let message = if !layout.inline {
        None
    } else if card.summary.is_empty() {
        card.body.lines().next()
    } else {
        Some(card.summary.as_str())
    };
    let label = div()
        .debug_selector(|| format!("notification-source-{}", card.id))
        .min_w_0()
        .truncate()
        .text_size(p.interface.px(12.))
        .font_weight(p.interface.emphasis())
        .text_color(rgb(signal(p.ui)))
        .child(name.to_owned());
    let source = if let Some(message) = message {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(label.flex_none().max_w(p.grow(74.)))
            .child(
                div()
                    .debug_selector(|| format!("notification-text-{}", card.id))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.text))
                    .child(message.to_owned()),
            )
    } else {
        label.flex_1()
    };
    div()
        .h(p.interface.line(APP_LINE))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(if compact { 4. } else { 8. }))
        .line_height(p.interface.line(APP_LINE))
        .child(source)
        .when(card.timeout.is_none(), |d| {
            let hint = div()
                .flex_none()
                .debug_selector(|| format!("notification-dismiss-{}", card.id));
            d.child(if compact {
                hint.size(px(14.)).child(p.icon(Icon::Close, p.muted, 14.))
            } else {
                hint.text_size(p.interface.px(11.5))
                    .text_color(rgb(p.muted))
                    .child("Click to dismiss")
            })
        })
}

fn body_text(body: &str, lines: usize) -> String {
    if lines == 1
        && let Some((first, rest)) = body.split_once('\n')
    {
        if !rest.trim().is_empty() {
            return format!("{}…", first.trim_end());
        }
        return first.to_owned();
    }
    body.to_owned()
}

impl CardsView {
    fn button(&self, card: &Card, at: usize, action: &CardAction, p: Palette) -> Stateful<Div> {
        let (id, seq, key) = (card.id, card.seq, action.key.clone());
        let model = self.model.clone();
        div()
            .id(("notification-button", at))
            .debug_selector(|| format!("notification-button-{id}-{at}"))
            .role(Role::Button)
            .aria_label(action.label.clone())
            .h(px(button_height(p.interface)))
            .min_w_0()
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.surface))
            .hover(move |s| s.bg(rgb(p.surface_elevated)))
            .text_size(p.interface.px(BUTTON_SIZE))
            .font_weight(p.interface.emphasis())
            .text_color(rgb(p.text))
            .on_click(move |event, _, cx| {
                cx.stop_propagation();
                if !event.is_keyboard() && event.click_count() == 1 {
                    let (model, key) = (model.clone(), key.clone());
                    cx.defer(move |cx| press(&model, id, seq, key, cx));
                }
            })
            .child(div().min_w_0().truncate().child(action.label.clone()))
    }

    fn card(&self, card: &Card, lines: Lines, p: Palette, hovered: bool) -> Stateful<Div> {
        let (id, seq) = (card.id, card.seq);
        let model = self.model.clone();
        let spacing = self.layout.spacing;
        div()
            .id(("notification", seq))
            .w_full()
            .h(px(lines.height(spacing, p.interface)))
            .flex_none()
            .overflow_hidden()
            .px(px(self.layout.pad_x))
            .py(px(spacing.pad))
            .rounded(px(if self.layout.inline { 6. } else { 10. }))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(spacing.row_gap))
            .cursor_pointer()
            .when(hovered, |d| d.hover(move |s| s.bg(rgb(p.surface))))
            .on_click(move |event, _, cx| {
                if !event.is_keyboard() && event.click_count() == 1 {
                    let model = model.clone();
                    cx.defer(move |cx| dismiss(&model, id, seq, cx));
                }
            })
            .child(source(card, &self.layout, p))
            .when(lines.summary > 0, |d| {
                d.child(
                    div()
                        .debug_selector(|| format!("notification-summary-{id}"))
                        .h(p.interface.line(SUMMARY_LINE) * lines.summary as f32)
                        .flex_none()
                        .text_size(p.interface.px(SUMMARY_SIZE))
                        .line_height(p.interface.line(SUMMARY_LINE))
                        .font_weight(p.interface.emphasis())
                        .text_color(rgb(p.text))
                        .when(lines.more_summary, Styled::text_ellipsis)
                        .line_clamp(lines.summary)
                        .child(card.summary.clone()),
                )
            })
            .when(lines.body > 0, |d| {
                d.child(
                    div()
                        .debug_selector(|| format!("notification-body-{id}"))
                        .h(p.interface.line(BODY_LINE) * lines.body as f32)
                        .flex_none()
                        .text_size(p.interface.px(BODY_SIZE))
                        .line_height(p.interface.line(BODY_LINE))
                        .text_color(rgb(p.muted))
                        .when(lines.more_body, Styled::text_ellipsis)
                        .line_clamp(lines.body)
                        .child(body_text(&card.body, lines.body)),
                )
            })
            .when(lines.buttons, |d| {
                d.child(
                    div()
                        .id(("notification-buttons", seq))
                        .mt_auto()
                        .h(px(button_height(p.interface)))
                        .flex_none()
                        .flex()
                        .gap(px(6.))
                        .children(
                            card.actions
                                .iter()
                                .enumerate()
                                .map(|(at, action)| self.button(card, at, action, p)),
                        ),
                )
            })
    }
}

fn palette(m: &crate::model::Model, display: Size<Pixels>) -> Palette {
    crate::ui::display_palette(m.palette(), display.width.into())
}

impl Render for CardsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = palette(m, self.layout.display);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(self.layout.spacing.gap))
            .font(p.interface.font())
            .children(
                m.notifications
                    .shown()
                    .iter()
                    .zip(&self.layout.rows)
                    .map(|(card, &lines)| self.card(card, lines, p, window.is_window_hovered())),
            )
    }
}

/// Whether the desktop may show a card now: connected, and not locked.
fn may_show(model: &Entity<Model>, cx: &App) -> bool {
    let snapshot = &model.read(cx).snapshot;
    snapshot.connected && !snapshot.locked
}

fn answer(model: &Entity<Model>, id: u32, reason: CloseReason, cx: &App) {
    let model = model.read(cx);
    if let Some(link) = &model.notify_link {
        link.closed(model.notifications.from(), id, reason);
    }
}

fn hidden(model: &Entity<Model>, id: u32, why: Hide, cx: &App) {
    log::info!("SHELL notification hide id={id} reason={}", why.name());
    answer(model, id, why.reason(), cx);
}

fn dropped(model: &Entity<Model>, id: u32, why: &str, cx: &App) {
    log::info!("SHELL notification dropped id={id} reason={why}");
    answer(model, id, CloseReason::Undefined, cx);
}

/// Takes one message from connection `number` of the notification service.
pub(crate) fn receive(model: &Entity<Model>, number: u64, message: ToShell, cx: &mut App) {
    let Some(link) = model.read(cx).notify_link.clone() else {
        return;
    };
    link.taken();
    if !link.is_live(number) {
        return;
    }
    model.update(cx, |m, _| m.notifications.set_from(number));
    match message {
        ToShell::Show {
            id,
            app,
            summary,
            body,
            urgency,
            timeout_ms,
            actions,
        } => {
            // Notify Lever of the app name only (never summary/body), even when locked or suppressed.
            if let Some(word) = word_for_lever(&app)
                && let Some(tx) = model.read(cx).agent_tx.as_ref()
            {
                tx.dispatch(word);
            }
            if !may_show(model, cx) {
                dropped(model, id, "locked", cx);
                return;
            }
            let Some(shown) = model.update(cx, |m, _| {
                let shown = m.notifications.show(id, &app, &summary, &body, urgency, timeout_ms)?;
                m.notifications.add_buttons(shown.seq, &actions);
                Some(shown)
            }) else {
                dropped(model, id, "critical-cards-up", cx);
                return;
            };
            log::info!(
                "SHELL notification show id={id} app={:?} urgency={} stays={}",
                shown.app,
                urgency.name(),
                shown
                    .timeout
                    .map_or("until-clicked".to_string(), |t| format!("{}ms", t.as_millis()))
            );
            if let Some(out) = shown.pushed_out {
                hidden(model, out, Hide::PushedOut, cx);
            }
            if let Some(timeout) = shown.timeout {
                let seq = shown.seq;
                let expire = model.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(timeout).await;
                    cx.update(|cx| {
                        if expire.update(cx, |m, _| m.notifications.remove_showing(id, seq)) {
                            hidden(&expire, id, Hide::Expired, cx);
                            sync(&expire, cx);
                        }
                    });
                })
                .detach();
            }
            sync(model, cx);
        }
        ToShell::Close { id } => {
            if model.update(cx, |m, _| m.notifications.close(id)) {
                hidden(model, id, Hide::Closed, cx);
                sync(model, cx);
            }
        }
    }
}

/// What Lever is told of a notification from `app`: the app's name, bounded
/// and cleaned as a card shows it, and nothing else.
fn word_for_lever(app: &str) -> Option<crate::agent::types::AgentCommand> {
    let app = clean_text(app, MAX_APP_NAME, false);
    let app = app.trim();
    (!app.is_empty()).then(|| crate::agent::types::AgentCommand::Notified { app: app.to_string() })
}

fn press(model: &Entity<Model>, id: u32, seq: u64, key: String, cx: &mut App) {
    if model.update(cx, |m, _| m.notifications.remove_showing(id, seq)) {
        let m = model.read(cx);
        if let Some(link) = &m.notify_link {
            link.pressed(m.notifications.from(), id, key);
        }
        hidden(model, id, Hide::Dismissed, cx);
        sync(model, cx);
    }
}

/// The person clicked a card.
fn dismiss(model: &Entity<Model>, id: u32, seq: u64, cx: &mut App) {
    if model.update(cx, |m, _| m.notifications.remove_showing(id, seq)) {
        hidden(model, id, Hide::Dismissed, cx);
        sync(model, cx);
    }
}

/// Takes every card down, as locking does.
pub(crate) fn close_all(model: &Entity<Model>, cx: &mut App) {
    let ids = model.update(cx, |m, _| m.notifications.clear());
    for id in ids {
        hidden(model, id, Hide::Locked, cx);
    }
    sync(model, cx);
}

/// The service went, or another took its place: its cards go, with no one
/// to tell.
pub(crate) fn connection_ended(model: &Entity<Model>, cx: &mut App) {
    if let Some(link) = &model.read(cx).notify_link {
        link.end_taken();
    }
    let ids = model.update(cx, |m, _| m.notifications.clear());
    for id in ids {
        log::info!("SHELL notification hide id={id} reason=service-gone");
    }
    sync(model, cx);
}

/// How wide the drawer is while it is up. A window of the Agent's own takes
/// no room from the cards.
fn agent_width(model: &Entity<Model>, cx: &mut App) -> Option<Beside> {
    if model.read(cx).drawer_place.popped {
        return None;
    }
    let window = crate::drawer::agent_window(model.read(cx))?;
    window
        .update(cx, |surface, window, _| Beside {
            drawer: f32::from(window.viewport_size().width),
            display: surface.display_width,
        })
        .ok()
}

/// Opens, moves, sizes, or closes the cards' layer to fit the cards, and
/// draws them again.
pub(crate) fn sync(model: &Entity<Model>, cx: &mut App) {
    sync_with(model, true, cx);
}

/// Moves the cards' layer if the Agent's surface came up or went, and
/// otherwise draws nothing.
pub(crate) fn follow_agent(model: &Entity<Model>, cx: &mut App) {
    if model.read(cx).notify_window.is_some() {
        sync_with(model, false, cx);
    }
}

fn cards_window(model: &Model) -> Option<WindowHandle<CardsView>> {
    model.notify_window.and_then(|(window, _)| window.downcast())
}

fn display_size(window: Option<WindowHandle<CardsView>>, cx: &mut App) -> Size<Pixels> {
    window
        .and_then(|handle| handle.update(cx, |_, w, cx| layer_display_size(w, cx)).ok().flatten())
        .or_else(|| cx.displays().into_iter().next().map(|d| d.bounds().size))
        .unwrap_or_else(|| size(px(WIDTH + 2. * EDGE), px(480.)))
}

fn sync_with(model: &Entity<Model>, redraw: bool, cx: &mut App) {
    let agent = agent_width(model, cx);
    let window = cards_window(model.read(cx));
    let display = display_size(window, cx);
    let have = model.read(cx).notify_window.map(|(_, place)| place);
    if !redraw
        && have.is_some_and(|place| (place.right - layout::right(agent)).abs() < 0.5)
        && window.is_some_and(|w| {
            w.read(cx).is_ok_and(|v| {
                let p = palette(model.read(cx), display);
                v.layout.display == display && v.layout.face == p.interface && v.layout.style == p.style
            })
        })
    {
        return;
    }
    let m = model.read(cx);
    let p = palette(m, display);
    let layout = Layout::fit(m.notifications.shown(), display, p.interface, p.style, cx);
    let want = layout.place(agent);
    if let (Some(w), Some(place), Some(previous)) = (window, want, have)
        && (place.top - previous.top).abs() < 0.5
        && (place.right - previous.right).abs() < 0.5
    {
        if place != previous {
            model.update(cx, |m, _| m.notify_window = Some((w.into(), place)));
        }
        let _ = w.update(cx, |v, window, cx| {
            v.layout = layout;
            if place != previous {
                window.resize(size(px(place.width), px(place.height)));
            }
            cx.notify();
        });
        return;
    }
    if let Some((w, _)) = model.update(cx, |m, _| m.notify_window.take()) {
        let _ = w.update(cx, |_, w, _| w.remove_window());
    }
    let Some(place) = want else {
        return;
    };
    let view_model = model.clone();
    match cx.open_window(
        with_margin(
            layer(
                NOTIFICATIONS_LAYER,
                Layer::Overlay,
                Anchor::TOP | Anchor::RIGHT,
                place.width,
                place.height,
                Some(-1.),
                KeyboardInteractivity::None,
            ),
            (px(place.top), px(place.right), px(0.), px(0.)),
        ),
        move |window, cx| {
            cx.new(|cx| {
                cx.observe_window_bounds(window, |view: &mut CardsView, _, cx| {
                    let model = view.model.clone();
                    cx.defer(move |cx| follow_agent(&model, cx));
                })
                .detach();
                CardsView {
                    model: view_model,
                    layout,
                }
            })
        },
    ) {
        Ok(w) => model.update(cx, |m, _| m.notify_window = Some((w.into(), place))),
        Err(e) => log::error!("Opening the notifications layer: {e}"),
    }
}

#[cfg(test)]
mod tests;
