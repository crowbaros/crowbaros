// SPDX-License-Identifier: MIT
//! How the cards are drawn: one layer at the top right, under the bar, that
//! takes no keyboard, sized to the cards it holds so it covers nothing else.
//! Plain text on the canvas with a one-pixel line, as the volume pill is,
//! with no shadow, blur, or motion. It moves left of the Agent's surface
//! while that is up, so it never covers it.

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{Card, Hide};
use crate::ui::{BAR_HEIGHT, Model, layer_with_margin};
use crowbar_ipc::notifications::{CloseReason, MAX_APP_NAME, ToShell, clean_text};

/// The cards' width, and the gaps around and between them.
pub const WIDTH: f32 = 320.;
const EDGE: f32 = 12.;
const GAP: f32 = 8.;

/// A card's padding and border, and each line's height.
const PAD_X: f32 = 14.;
const PAD_Y: f32 = 12.;
const BORDER: f32 = 1.;
const APP_LINE: f32 = 15.;
const SUMMARY_LINE: f32 = 18.;
const BODY_LINE: f32 = 17.;
const ROW_GAP: f32 = 4.;
/// The most lines of a summary and of a body a card shows.
const SUMMARY_LINES: usize = 2;
const BODY_LINES: usize = 4;
/// About how many characters fit on a line of the summary and of the body.
/// A line that does not fit ends in an ellipsis.
const SUMMARY_CHARS: usize = 40;
const BODY_CHARS: usize = 46;

/// How many lines `text` takes at about `per_line` characters a line, at
/// most `max`: none for no text.
pub fn lines(text: &str, per_line: usize, max: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let wrapped: usize = text
        .split('\n')
        .map(|line| line.chars().count().div_ceil(per_line).max(1))
        .sum();
    wrapped.min(max)
}

/// The lines of a card's summary and body.
fn card_lines(card: &Card) -> (usize, usize) {
    (
        lines(&card.summary, SUMMARY_CHARS, SUMMARY_LINES),
        lines(&card.body, BODY_CHARS, BODY_LINES),
    )
}

/// A card's height.
pub fn card_height(card: &Card) -> f32 {
    let (summary, body) = card_lines(card);
    let mut height = 2. * (PAD_Y + BORDER) + APP_LINE;
    if summary > 0 {
        height += ROW_GAP + summary as f32 * SUMMARY_LINE;
    }
    if body > 0 {
        height += ROW_GAP + body as f32 * BODY_LINE;
    }
    height
}

/// Where the layer is: its height and its distance from the right edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub height: f32,
    pub right: f32,
}

/// How wide the drawer is and how wide its display, while the drawer is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beside {
    pub drawer: f32,
    pub display: f32,
}

/// Where cards sit, or `None` with none: under the bar, and left of the
/// drawer while it is up. A drawer dragged so wide that a card would not
/// fit beside it has the cards over it, at the display's edge, so a card is
/// never off the display.
pub fn place(cards: &[Card], agent: Option<Beside>) -> Option<Place> {
    if cards.is_empty() {
        return None;
    }
    let height = cards.iter().map(card_height).sum::<f32>() + GAP * (cards.len() - 1) as f32;
    let beside = agent
        .filter(|at| at.display - at.drawer >= WIDTH + 2. * EDGE)
        .map_or(0., |at| at.drawer);
    Some(Place {
        height,
        right: EDGE + beside,
    })
}

pub struct CardsView {
    model: Entity<Model>,
}

impl Render for CardsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let cards = m.notifications.shown().to_vec();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .font_family("Manrope")
            .children(cards.into_iter().map(|card| {
                let (summary_lines, body_lines) = card_lines(&card);
                let id = card.id;
                let model = self.model.clone();
                div()
                    .id(("notification", id as usize))
                    .w_full()
                    .h(px(card_height(&card)))
                    .flex_none()
                    .overflow_hidden()
                    .px(px(PAD_X))
                    .py(px(PAD_Y))
                    .rounded(px(10.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .flex()
                    .flex_col()
                    .gap(px(ROW_GAP))
                    .on_click(move |_, _, cx| {
                        let model = model.clone();
                        cx.defer(move |cx| super::dismiss(&model, id, cx));
                    })
                    .child(
                        div()
                            .h(px(APP_LINE))
                            .font_family("IBM Plex Mono")
                            .text_size(px(11.))
                            .line_height(px(APP_LINE))
                            .text_color(rgb(p.muted))
                            .truncate()
                            .child(card.app),
                    )
                    .when(summary_lines > 0, |d| {
                        d.child(
                            div()
                                .h(px(summary_lines as f32 * SUMMARY_LINE))
                                .text_size(px(13.))
                                .line_height(px(SUMMARY_LINE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                                .line_clamp(summary_lines)
                                .child(card.summary),
                        )
                    })
                    .when(body_lines > 0, |d| {
                        d.child(
                            div()
                                .h(px(body_lines as f32 * BODY_LINE))
                                .text_size(px(12.))
                                .line_height(px(BODY_LINE))
                                .text_color(rgb(p.muted))
                                .line_clamp(body_lines)
                                .child(card.body),
                        )
                    })
            }))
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
pub fn receive(model: &Entity<Model>, number: u64, message: ToShell, cx: &mut App) {
    let Some(link) = model.read(cx).notify_link.clone() else {
        return;
    };
    link.taken();
    // What a service sent before another took its place is not drawn.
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
        } => {
            // A thread may wait on a notification: Lever hears which app sent
            // it, whether or not it is drawn, and never its words.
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
                m.notifications.show(id, &app, &summary, &body, urgency, timeout_ms)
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
                        if expire.update(cx, |m, _| m.notifications.expire(id, seq)) {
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

/// The person clicked a card.
pub fn dismiss(model: &Entity<Model>, id: u32, cx: &mut App) {
    if model.update(cx, |m, _| m.notifications.close(id)) {
        hidden(model, id, Hide::Dismissed, cx);
        sync(model, cx);
    }
}

/// Takes every card down, as locking does.
pub fn close_all(model: &Entity<Model>, cx: &mut App) {
    let ids = model.update(cx, |m, _| m.notifications.clear());
    for id in ids {
        hidden(model, id, Hide::Locked, cx);
    }
    sync(model, cx);
}

/// The service went, or another took its place: its cards go, with no one
/// to tell.
pub fn connection_ended(model: &Entity<Model>, cx: &mut App) {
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
    let window = model.read(cx).agent_window?;
    window
        .update(cx, |surface, window, _| Beside {
            drawer: f32::from(window.viewport_size().width),
            display: surface.display_width,
        })
        .ok()
}

/// Opens, moves, sizes, or closes the cards' layer to fit the cards, and
/// draws them again.
pub fn sync(model: &Entity<Model>, cx: &mut App) {
    sync_with(model, true, cx);
}

/// Moves the cards' layer if the Agent's surface came up or went, and
/// otherwise draws nothing.
pub fn follow_agent(model: &Entity<Model>, cx: &mut App) {
    if model.read(cx).notify_window.is_some() {
        sync_with(model, false, cx);
    }
}

fn sync_with(model: &Entity<Model>, redraw: bool, cx: &mut App) {
    let agent = agent_width(model, cx);
    let want = place(model.read(cx).notifications.shown(), agent);
    let have = model.read(cx).notify_window.map(|(_, place)| place);
    if want == have {
        if redraw && let Some((w, _)) = model.read(cx).notify_window {
            let _ = w.update(cx, |_, _, cx| cx.notify());
        }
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
        layer_with_margin(
            "notifications",
            Layer::Overlay,
            Anchor::TOP | Anchor::RIGHT,
            WIDTH,
            place.height,
            Some(-1.),
            Some((px(BAR_HEIGHT + EDGE), px(place.right), px(0.), px(0.))),
            KeyboardInteractivity::None,
        ),
        move |_, cx| cx.new(|_| CardsView { model: view_model }),
    ) {
        Ok(w) => model.update(cx, |m, _| m.notify_window = Some((w, place))),
        Err(e) => log::error!("Opening the notifications layer: {e}"),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude brings its own `test` attribute.
    use super::{Beside, Card, EDGE, GAP, WIDTH, card_height, lines, place, word_for_lever};
    use crate::agent::types::AgentCommand;
    use crowbar_ipc::notifications::Urgency;

    fn card(summary: &str, body: &str) -> Card {
        Card {
            id: 1,
            app: "app".into(),
            summary: summary.into(),
            body: body.into(),
            urgency: Urgency::Normal,
            timeout: None,
            seq: 1,
        }
    }

    #[test]
    fn text_takes_lines_up_to_its_bound() {
        assert_eq!(lines("", 40, 4), 0);
        assert_eq!(lines("short", 40, 4), 1);
        assert_eq!(lines(&"x".repeat(41), 40, 4), 2);
        assert_eq!(lines("a\nb\n\nc", 40, 4), 4);
        assert_eq!(lines(&"x".repeat(10_000), 40, 4), 4);
    }

    #[test]
    fn a_card_is_as_tall_as_its_text_and_no_taller_than_its_bound() {
        let only_app = card_height(&card("", ""));
        let summary = card_height(&card("Build done", ""));
        let both = card_height(&card("Build done", "All tests passed"));
        let longest = card_height(&card(&"s".repeat(500), &"b".repeat(5000)));
        assert!(only_app < summary && summary < both && both < longest);
        assert_eq!(longest, card_height(&card(&"s".repeat(90), &"b\n".repeat(50))));
        assert!(longest < 160.);
    }

    #[test]
    fn cards_sit_under_the_bar_and_left_of_the_agents_surface() {
        assert_eq!(place(&[], None), None);
        let cards = [card("a", ""), card("b", "c")];
        let alone = place(&cards, None).unwrap();
        assert_eq!(alone.right, EDGE);
        assert_eq!(alone.height, card_height(&cards[0]) + card_height(&cards[1]) + GAP);
        let beside = |drawer: f32| place(&cards, Some(Beside { drawer, display: 1280. })).unwrap().right;
        assert_eq!(beside(400.), EDGE + 400.);
        // The widest drawer that leaves a card room beside it.
        assert_eq!(beside(1280. - WIDTH - 2. * EDGE), EDGE + 1280. - WIDTH - 2. * EDGE);
        // Wider than that, the cards sit over the drawer: none is off the display.
        assert_eq!(beside(1280. - WIDTH - 2. * EDGE + 1.), EDGE);
        assert_eq!(beside(1160.), EDGE);
    }

    #[test]
    fn lever_hears_which_app_sent_a_notification_and_nothing_more() {
        assert_eq!(
            word_for_lever("  Firefox\u{202e} "),
            Some(AgentCommand::Notified { app: "Firefox".into() })
        );
        let long = "a".repeat(200);
        match word_for_lever(&long) {
            Some(AgentCommand::Notified { app }) => assert!(app.chars().count() <= 64, "{app}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(word_for_lever(" \u{7} "), None);
    }
}
