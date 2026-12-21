// SPDX-License-Identifier: MIT
use proptest::prelude::*;

use super::{
    fit::{self, Fit},
    order::{Parts, Stop, order, step},
};
use crate::{composer, theme::Palette};
use crowbar_theme::typography::TextSize;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn palette(size: TextSize, cramped: bool) -> Palette {
    let mut p = Palette::default();
    p.ui = p.ui.with_text_size(size);
    if cramped {
        p.ui = p.ui.cramped(TextSize::DEFAULT);
    }
    p
}

fn text() -> impl Strategy<Value = (TextSize, bool)> {
    (proptest::sample::select(TextSize::STOPS.to_vec()), any::<bool>())
}

fn parts() -> impl Strategy<Value = Parts> {
    (
        (any::<bool>(), any::<bool>()),
        any::<bool>(),
        any::<bool>(),
        proptest::collection::btree_set(0_u64..64, 0..5),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |((close, source), destination, attach, pictures, remove, open, disabled)| Parts {
                close,
                source,
                destination,
                attach,
                pictures: pictures.into_iter().collect(),
                remove,
                open,
                disabled,
            },
        )
}

proptest! {
    #[test]
    fn the_order_holds_each_shown_part_once_and_reads_from_the_quote_to_its_actions(parts in parts()) {
        let stops = order(&parts);
        let place = |stop: Stop| stops.iter().position(|s| *s == stop);
        for (stop, shown) in [
            (Stop::Close, parts.close),
            (Stop::Source, parts.source),
            (Stop::Destination, parts.destination),
            (Stop::Attach, parts.attach),
            (Stop::Comment, true),
            (Stop::Remove, parts.remove),
            (Stop::Cancel, true),
            (Stop::Confirm, !parts.disabled),
            (Stop::Open, parts.open && !parts.disabled),
        ] {
            prop_assert_eq!(stops.iter().filter(|s| **s == stop).count(), usize::from(shown));
        }
        let pictures: Vec<u64> = stops.iter().filter_map(|s| match s {
            Stop::Picture(id) => Some(*id),
            _ => None,
        }).collect();
        prop_assert_eq!(&pictures, &parts.pictures);
        let comment = place(Stop::Comment).unwrap();
        prop_assert!(place(Stop::Close).is_none_or(|at| at == 0));
        prop_assert!(place(Stop::Source).is_none_or(|at| at == usize::from(parts.close)));
        for before in [Stop::Destination, Stop::Attach].into_iter().chain(pictures.iter().map(|&id| Stop::Picture(id))) {
            prop_assert!(place(before).is_none_or(|at| at < comment));
        }
        let cancel = place(Stop::Cancel).unwrap();
        prop_assert!(place(Stop::Remove).is_none_or(|at| comment < at && at < cancel));
        prop_assert!(comment < cancel);
        prop_assert!(place(Stop::Confirm).is_none_or(|at| at == cancel + 1));
        prop_assert!(place(Stop::Open).is_none_or(|at| Some(at) == place(Stop::Confirm).map(|c| c + 1)));
        prop_assert_eq!(stops.last().copied(), [Stop::Open, Stop::Confirm, Stop::Cancel].into_iter().find(|s| place(*s).is_some()));
    }

    #[test]
    fn tab_reaches_every_stop_and_shift_tab_undoes_it(parts in parts(), start in 0_usize..16, steps in 0_usize..32) {
        let stops = order(&parts);
        let mut at = stops[start % stops.len()];
        let first = at;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..stops.len() {
            seen.insert(at);
            at = step(&stops, Some(at), true).unwrap();
        }
        prop_assert_eq!(at, first);
        prop_assert_eq!(seen.len(), stops.len());
        let mut there = first;
        for _ in 0..steps {
            there = step(&stops, Some(there), true).unwrap();
        }
        for _ in 0..steps {
            there = step(&stops, Some(there), false).unwrap();
        }
        prop_assert_eq!(there, first);
    }

    #[test]
    fn from_outside_the_card_either_key_starts_at_the_comment(parts in parts(), forward in any::<bool>()) {
        prop_assert_eq!(step(&order(&parts), None, forward), Some(Stop::Comment));
    }

    #[test]
    fn the_comment_grows_in_whole_lines_and_keeps_the_card_inside_its_room(
        room in 0_f32..1600.,
        parts in 0_f32..400.,
        excerpt in any::<bool>(),
        (size, cramped) in text(),
    ) {
        let p = palette(size, cramped);
        let one = f32::from(composer::box_height(1, p));
        let fit = Fit::new(room, parts, excerpt, p);
        prop_assert!(near(composer::whole_line_height(fit.comment, p), fit.comment));
        prop_assert!(fit.comment >= one);
        prop_assert!(fit.comment <= composer::whole_line_height(f32::MAX, p));
        let least = fit.height(parts, excerpt, p) - fit.comment + one;
        if room >= least {
            prop_assert!(fit.height(parts, excerpt, p) <= room);
        }
        prop_assert_eq!(fit.excerpt_lines, if room < f32::from(p.grow(288.)) { 2 } else { 4 });
    }

    #[test]
    fn larger_text_never_makes_the_card_shorter_and_a_cramped_card_is_as_tall_as_designed(
        parts in 0_f32..400.,
        excerpt in any::<bool>(),
        smaller in 0_usize..TextSize::STOPS.len(),
        larger in 0_usize..TextSize::STOPS.len(),
    ) {
        let (smaller, larger) = (smaller.min(larger), smaller.max(larger));
        let height = |p: Palette| {
            let fit = Fit { comment: composer::box_height(1, p).into(), ..Fit::new(f32::MAX, parts, excerpt, p) };
            fit.height(parts, excerpt, p)
        };
        let at = |stop: usize, cramped: bool| height(palette(TextSize::STOPS[stop], cramped));
        prop_assert!(at(smaller, false) <= at(larger, false));
        let designed = at(TextSize::STOPS.iter().position(TextSize::is_default).unwrap(), false);
        prop_assert!(at(larger, true) <= designed);
        if TextSize::STOPS[larger] >= TextSize::DEFAULT {
            prop_assert!(near(at(larger, true), designed));
        }
    }

    #[test]
    fn more_room_never_shrinks_the_comment_on_either_side_of_the_short_card(
        a in 0_f32..1600.,
        b in 0_f32..1600.,
        parts in 0_f32..400.,
        excerpt in any::<bool>(),
        (size, cramped) in text(),
    ) {
        let p = palette(size, cramped);
        let short = f32::from(p.grow(288.));
        let (low, high) = if a <= b { (a, b) } else { (b, a) };
        prop_assume!((low < short) == (high < short));
        prop_assert!(Fit::new(low, parts, excerpt, p).comment <= Fit::new(high, parts, excerpt, p).comment);
    }

    #[test]
    fn pictures_fit_across_the_card(
        count in 1_usize..8,
        width in 240_f32..900.,
        tallest in 0_f32..1600.,
        (size, cramped) in text(),
    ) {
        let ((w, h), lines) = fit::pictures(count, width, tallest, palette(size, cramped));
        let inner = width - 2. * (fit::PADDING + fit::BORDER);
        let across = count.div_ceil(lines);
        prop_assert!(across as f32 * w + (across - 1) as f32 * 6. <= inner + 0.01);
        prop_assert!((56. ..=144.).contains(&h));
    }
}

#[test]
fn a_tall_drawer_card_keeps_the_comment_room_it_had() {
    let p = Palette::default();
    for room in [288_f32, 360., 520., 900.] {
        let fit = Fit::new(room, 0., true, p);
        assert!(near(
            fit.comment,
            composer::whole_line_height(room - 120. - 72. - 16., p)
        ));
    }
    let short = Fit::new(240., 0., true, p);
    assert!(near(
        short.comment,
        composer::whole_line_height(240. - 120. - 36. - 10., p)
    ));
}

struct Host {
    card: super::QuoteCard,
    open: Option<&'static str>,
    heard: std::rc::Rc<std::cell::RefCell<Vec<super::CardEvent>>>,
}

impl gpui::Render for Host {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        use gpui::ParentElement;
        let heard = self.heard.clone();
        let report: super::Report = std::rc::Rc::new(move |event, _, _| heard.borrow_mut().push(*event));
        let card = super::Card {
            actions: super::Actions {
                confirm: "Add",
                open: self.open,
                enabled: false,
                hint: "".into(),
            },
            width: 380.,
            room: 400.,
            tallest: 400.,
            ..super::Card::default()
        };
        let p = crate::theme::Palette::for_preferences(&crate::theme::before_any_is_read());
        gpui::div().child(self.card.render(card, p, window, cx, report))
    }
}

#[gpui::test]
fn a_disabled_card_reports_blocked_only_for_a_key_that_would_have_confirmed(cx: &mut gpui::TestAppContext) {
    use super::CardEvent::Blocked;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (open, ctrl_enter) in [(None, vec![]), (Some("Open draft"), vec![Blocked])] {
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let host_heard = heard.clone();
        let window = cx.add_window(move |window, cx| {
            let p = crate::theme::Palette::for_preferences(&crate::theme::before_any_is_read());
            let card = super::QuoteCard::new(p, cx);
            card.focus_comment(window, cx);
            Host {
                card,
                open,
                heard: host_heard,
            }
        });
        let mut win = gpui::VisualTestContext::from_window(window.into(), cx);
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-enter");
        assert_eq!(*heard.borrow(), ctrl_enter, "{open:?}");
        heard.borrow_mut().clear();
        win.simulate_keystrokes("enter");
        assert_eq!(*heard.borrow(), [Blocked], "{open:?}");
    }
}
