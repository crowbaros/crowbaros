// SPDX-License-Identifier: MIT
//! The card where a person reviews a quote and comments on it before it is
//! staged. The drawer shows it over a selection in a thread, and the Quote
//! window shows it at the pointer for a quote from anywhere else. Both take
//! the comment field, the actions, the focus order and the keys from here.
//! The parts only one of them needs are optional.

mod excerpt;
mod fit;
mod order;
#[cfg(test)]
mod tests;

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use gpui::{prelude::*, *};

#[cfg(test)]
pub(crate) use excerpt::drawn;
pub(crate) use excerpt::{
    Excerpt, Fit as ExcerptFit, around_runs, fitted as quote_words, preview_snippet, quote_preview,
};
pub(crate) use fit::Fit;
pub(crate) use order::{Parts, Stop};

use crate::{
    composer::{self, Composer},
    theme::{Palette, literal_font},
    tokens,
    ui::{self, icon},
};

/// What the person did in a card, for its host to carry out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardEvent {
    /// Stage the quote, and with `open` also bring it up in the drawer.
    Confirm {
        open: bool,
    },
    Cancel,
    /// Enter or Ctrl+Enter while the confirm button can't be pressed, for a
    /// host that can say why or offer a way on.
    Blocked,
    /// Remove a staged quote being edited.
    Remove,
    /// Open or close the list of destinations.
    Destination,
    /// Attach or remove the visible image.
    Attach,
    RemovePicture(u64),
    /// Open the message a thread quote came from.
    OpenSource,
}

/// Where a host hears what the person did in its card.
pub(crate) type Report = Rc<dyn Fn(&CardEvent, &mut Window, &mut App)>;

/// What a host adds to each of the card's action buttons, given the
/// button's id, to keep track of where its buttons are.
pub(crate) type Mark = Rc<dyn Fn(SharedString) -> AnyElement>;

/// Where a quote from outside the drawer goes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Destination {
    pub(crate) title: String,
    pub(crate) detail: String,
    /// Whether the list to choose another is open.
    pub(crate) open: bool,
}

/// The offer to attach the image the person saw in the source app.
#[derive(Clone, Debug)]
pub(crate) struct Attach {
    pub(crate) label: &'static str,
    pub(crate) busy: bool,
}

/// A picture the quote carries.
#[derive(Clone)]
pub(crate) struct Picture {
    pub(crate) id: u64,
    pub(crate) label: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) render: Arc<RenderImage>,
}

/// The card's actions: Cancel, the confirm button and an optional one that
/// confirms and opens the destination, with the line that says which keys
/// do what.
#[derive(Clone, Debug, Default)]
pub(crate) struct Actions {
    pub(crate) confirm: &'static str,
    pub(crate) open: Option<&'static str>,
    pub(crate) enabled: bool,
    pub(crate) hint: SharedString,
}

/// One of a card's buttons: its place in the order, its id and what it
/// says.
#[derive(Clone, Debug)]
pub(crate) struct Button {
    pub(crate) stop: Stop,
    pub(crate) id: SharedString,
    pub(crate) label: SharedString,
    pub(crate) enabled: bool,
    /// The colour of the clock a confirm button shows in place of its label
    /// while text is still being pasted into the comment.
    pub(crate) ink: Option<u32>,
}

impl Button {
    pub(crate) fn new(stop: Stop, id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            stop,
            id: id.into(),
            label: label.into(),
            enabled: true,
            ink: None,
        }
    }

    pub(crate) fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub(crate) fn ink(self, ink: u32) -> Self {
        Self { ink: Some(ink), ..self }
    }
}

/// What one card shows this frame.
#[derive(Default)]
pub(crate) struct Card {
    pub(crate) excerpt: Excerpt,
    pub(crate) code_language: Option<String>,
    pub(crate) source: Option<String>,
    pub(crate) destination: Option<Destination>,
    pub(crate) notice: Option<&'static str>,
    /// Shown in place of the quote and its comment while the person chooses
    /// a destination.
    pub(crate) chooser: Option<AnyElement>,
    pub(crate) attach: Option<Attach>,
    pub(crate) pictures: Vec<Picture>,
    pub(crate) actions: Actions,
    pub(crate) mark: Option<Mark>,
    pub(crate) width: f32,
    /// The height from the card's top to the edge it must stay inside.
    pub(crate) room: f32,
    /// The tallest the card may grow anywhere it can be placed.
    pub(crate) tallest: f32,
}

impl Card {
    /// The height of the rows this card shows besides its header, excerpt,
    /// comment and actions.
    pub(crate) fn parts_height(&self, p: Palette) -> f32 {
        let row = |shown: bool, height: f32| if shown { height + fit::GAP } else { 0. };
        let line = f32::from(fit::line(p));
        let source_lines = self.source.as_deref().map_or(0, |label| label.lines().count() + 1);
        let mut height = row(self.source.is_some(), source_lines as f32 * line)
            + row(self.destination.is_some(), fit::destination_row(p))
            + row(self.notice.is_some(), 2. * line);
        if self.chooser.is_none() {
            let ((_, picture), lines) = fit::pictures(self.pictures.len(), self.width, self.tallest, p);
            height += row(self.attach.is_some(), fit::control(p).into())
                + row(!self.pictures.is_empty(), lines as f32 * (picture + 6.) - 6.)
                + row(self.actions.hint_apart(), 2. * f32::from(fit::hint_line(p)));
        }
        height
    }

    /// How this card fits its room at the text size of `p`.
    pub(crate) fn fit(&self, p: Palette) -> Fit {
        Fit::new(self.room, self.parts_height(p), !self.excerpt.is_empty(), p)
    }

    /// The card's height with `lines` of comment at the text size of `p`,
    /// for placing it before its room is known.
    pub(crate) fn estimated_height(&self, lines: usize, p: Palette) -> f32 {
        let (parts, excerpt) = (self.parts_height(p), !self.excerpt.is_empty());
        let fit = Fit {
            comment: composer::box_height(lines.max(1), p).into(),
            ..Fit::new(f32::MAX, parts, excerpt, p)
        };
        fit.height(parts, excerpt, p)
    }

    fn parts(&self) -> Parts {
        if self.chooser.is_some() {
            return Parts {
                close: true,
                destination: self.destination.is_some(),
                ..Parts::default()
            };
        }
        Parts {
            close: true,
            source: false,
            destination: self.destination.is_some(),
            attach: self.attach.as_ref().is_some_and(|a| !a.busy),
            pictures: self.pictures.iter().map(|p| p.id).collect(),
            remove: false,
            open: self.actions.open.is_some(),
            disabled: !self.actions.enabled,
        }
    }
}

impl Actions {
    /// Whether the hint takes a line of its own above the actions, as it
    /// does beside three buttons, where it would not fit.
    pub(crate) fn hint_apart(&self) -> bool {
        self.open.is_some()
    }
}

/// How a card's keys behave this frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct Keys {
    pub(crate) order: Vec<Stop>,
    /// Enter confirms.
    pub(crate) confirm: bool,
    /// The card has an action that confirms and opens, which Ctrl+Enter
    /// presses.
    pub(crate) open: bool,
    /// Ctrl+P opens the list of destinations.
    pub(crate) destination: bool,
    /// Ctrl+I attaches the visible image.
    pub(crate) attach: bool,
    /// The list of destinations is open and takes Enter and Escape.
    pub(crate) choosing: bool,
    /// Something over the card, like a picture shown full size, has the keys.
    pub(crate) covered: bool,
}

impl Keys {
    /// The keys of a card showing `parts`.
    pub(crate) fn for_parts(parts: &Parts) -> Self {
        Self {
            order: order::order(parts),
            confirm: !parts.disabled,
            open: parts.open,
            ..Self::default()
        }
    }
}

/// A quote's card: its comment and the keyboard's places in it. A host
/// keeps one and draws it with what the quote shows each frame.
pub(crate) struct QuoteCard {
    comment: Entity<Composer>,
    card: FocusHandle,
    close: FocusHandle,
    source: FocusHandle,
    destination: FocusHandle,
    attach: FocusHandle,
    remove: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    open: FocusHandle,
    pictures: RefCell<HashMap<u64, FocusHandle>>,
    _comment_changed: Subscription,
}

impl QuoteCard {
    pub(crate) fn new<T: 'static>(palette: Palette, cx: &mut Context<T>) -> Self {
        let comment = cx.new(|cx| {
            let mut composer = Composer::new("Add a comment…", 4096, cx);
            composer.palette = palette;
            composer.trap_tab = true;
            composer
        });
        Self::with_comment(comment, cx)
    }

    pub(crate) fn with_comment<T: 'static>(comment: Entity<Composer>, cx: &mut Context<T>) -> Self {
        let comment_changed = cx.observe(&comment, |_, _, cx| cx.notify());
        Self {
            comment,
            card: cx.focus_handle(),
            close: cx.focus_handle(),
            source: cx.focus_handle(),
            destination: cx.focus_handle(),
            attach: cx.focus_handle(),
            remove: cx.focus_handle(),
            cancel: cx.focus_handle(),
            confirm: cx.focus_handle(),
            open: cx.focus_handle(),
            pictures: RefCell::new(HashMap::new()),
            _comment_changed: comment_changed,
        }
    }

    pub(crate) fn comment(&self) -> &Entity<Composer> {
        &self.comment
    }

    /// Starts writing the comment, with `text` already in it.
    pub(crate) fn begin(&self, text: String, model: &Entity<crate::model::Model>, cx: &mut App) {
        self.comment.update(cx, |input, cx| {
            input.guard_comment(model);
            input.begin_comment(text, cx);
        });
    }

    /// The comment as written, leaving the field empty.
    pub(crate) fn take_comment(&self, cx: &mut App) -> String {
        self.comment.update(cx, Composer::take_comment)
    }

    /// The comment as written, without space around it.
    pub(crate) fn comment_text(&self, cx: &App) -> String {
        self.comment.read(cx).text().trim().to_string()
    }

    pub(crate) fn set_palette(&self, palette: Palette, cx: &mut App) {
        self.comment.update(cx, |input, _| input.palette = palette);
    }

    /// Whether text is still being pasted into the comment, which holds
    /// the confirm action back until it lands.
    pub(crate) fn pasting(&self, cx: &App) -> bool {
        self.comment.read(cx).pasting_comment()
    }

    pub(crate) fn hint_ink(&self, p: Palette, fill: u32, cx: &App) -> u32 {
        let field = self.comment.read(cx);
        if field.pasting_comment() {
            crowbar_theme::ensure_contrast(p.text, fill, 4.5)
        } else if field.comment_paste_status().is_some() {
            crowbar_theme::ensure_contrast(p.warning(), fill, 4.5)
        } else {
            p.muted
        }
    }

    pub(crate) fn comment_focused(&self, window: &Window, cx: &App) -> bool {
        self.comment.focus_handle(cx).is_focused(window)
    }

    pub(crate) fn focus_comment(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.comment.focus_handle(cx), cx);
    }

    /// The card as a whole, for a host that keeps it in place and wants to
    /// know when the keyboard leaves it.
    pub(crate) fn card_focus(&self) -> &FocusHandle {
        &self.card
    }

    /// The comment's spelling menu, drawn over everything else.
    pub(crate) fn context_menu(&self, window: &Window, cx: &App) -> Option<Deferred> {
        Composer::context_menu_overlay(&self.comment, window, cx)
    }

    /// The keyboard's place for `stop`.
    pub(crate) fn handle(&self, stop: Stop, cx: &App) -> FocusHandle {
        match stop {
            Stop::Close => self.close.clone(),
            Stop::Source => self.source.clone(),
            Stop::Destination => self.destination.clone(),
            Stop::Attach => self.attach.clone(),
            Stop::Picture(id) => self
                .pictures
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| cx.focus_handle())
                .clone(),
            Stop::Comment => self.comment.focus_handle(cx),
            Stop::Remove => self.remove.clone(),
            Stop::Cancel => self.cancel.clone(),
            Stop::Confirm => self.confirm.clone(),
            Stop::Open => self.open.clone(),
        }
    }

    /// Gives `element` the card's keys: Tab and Shift+Tab through `keys.order`,
    /// Enter to confirm, Ctrl+Enter to confirm and open, Escape to cancel,
    /// and Ctrl+P and Ctrl+I for the parts that have them. When the stop
    /// that has the keyboard is no longer in the order, the comment takes it.
    pub(crate) fn keys(
        &self,
        element: Stateful<Div>,
        keys: Keys,
        report: Report,
        window: &Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.keep_focus(&keys.order, window, cx);
        let Keys {
            order,
            confirm,
            open,
            destination,
            attach,
            choosing,
            covered,
        } = keys;
        let places: Rc<[(Stop, FocusHandle)]> = order.iter().map(|&stop| (stop, self.handle(stop, cx))).collect();
        let step = Rc::new(move |forward: bool, window: &mut Window, cx: &mut App| {
            let at = places
                .iter()
                .find(|(_, handle)| handle.is_focused(window))
                .map(|(stop, _)| *stop);
            if let Some(next) = order::step(&order, at, forward)
                && let Some((_, handle)) = places.iter().find(|(stop, _)| *stop == next)
            {
                window.focus(handle, cx);
            }
        });
        let cancel = {
            let (comment, report) = (self.comment.clone(), report.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| cancel_or_close_menu(&comment, &report, window, cx))
        };
        let tab = |forward: bool| {
            let step = step.clone();
            move |window: &mut Window, cx: &mut App| {
                if covered {
                    cx.propagate();
                } else if !choosing {
                    step(forward, window, cx);
                }
            }
        };
        let escape = || {
            let cancel = cancel.clone();
            move |window: &mut Window, cx: &mut App| {
                if covered || choosing {
                    cx.propagate();
                } else {
                    cancel(window, cx);
                }
            }
        };
        let (forward, back, next, previous) = (tab(true), tab(false), tab(true), tab(false));
        let (dismiss, close) = (escape(), escape());
        element
            .key_context("QuoteCard")
            .on_action(move |_: &composer::Take, w, cx| forward(w, cx))
            .on_action(move |_: &composer::Outdent, w, cx| back(w, cx))
            .on_action(move |_: &ui::Next, w, cx| next(w, cx))
            .on_action(move |_: &ui::Previous, w, cx| previous(w, cx))
            .on_action(move |_: &composer::Dismiss, w, cx| dismiss(w, cx))
            .on_action(move |_: &ui::Close, w, cx| close(w, cx))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if covered {
                    return;
                }
                let key = event.keystroke.key.as_str();
                let mods = event.keystroke.modifiers;
                if mods.alt || mods.platform || mods.function {
                    return;
                }
                match key {
                    "escape" if !choosing => {
                        cx.stop_propagation();
                        cancel(window, cx);
                    }
                    "tab" if !mods.control => {
                        cx.stop_propagation();
                        if !choosing {
                            step(!mods.shift, window, cx);
                        }
                    }
                    "enter" if !mods.shift && !choosing => {
                        cx.stop_propagation();
                        if event.is_held || (mods.control && !open) {
                        } else if confirm {
                            report(&CardEvent::Confirm { open: mods.control }, window, cx);
                        } else {
                            report(&CardEvent::Blocked, window, cx);
                        }
                    }
                    "p" if mods.control && !mods.shift && destination => {
                        cx.stop_propagation();
                        if !event.is_held {
                            report(&CardEvent::Destination, window, cx);
                        }
                    }
                    "i" if mods.control && !mods.shift && attach && !choosing => {
                        cx.stop_propagation();
                        if !event.is_held {
                            report(&CardEvent::Attach, window, cx);
                        }
                    }
                    _ => {}
                }
            })
    }

    fn keep_focus(&self, order: &[Stop], window: &Window, cx: &mut App) {
        let mut pictures = self.pictures.borrow_mut();
        let own = [
            (Stop::Close, &self.close),
            (Stop::Source, &self.source),
            (Stop::Destination, &self.destination),
            (Stop::Attach, &self.attach),
            (Stop::Remove, &self.remove),
            (Stop::Cancel, &self.cancel),
            (Stop::Confirm, &self.confirm),
            (Stop::Open, &self.open),
        ]
        .into_iter()
        .chain(pictures.iter().map(|(&id, handle)| (Stop::Picture(id), handle)));
        let lost = own
            .filter(|(stop, handle)| !order.contains(stop) && handle.is_focused(window))
            .map(|(_, handle)| handle.clone())
            .next();
        if let Some(lost) = lost {
            let comment = self.comment.focus_handle(cx);
            window.defer(cx, move |window, cx| {
                if lost.is_focused(window) {
                    window.focus(&comment, cx);
                }
            });
        }
        pictures.retain(|&id, _| order.contains(&Stop::Picture(id)));
    }

    /// The comment field, without the size and corners its card gives it.
    pub(crate) fn field(&self, p: Palette, window: &Window, cx: &App) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .px(px(10.))
            .bg(rgb(tokens::field_fill(p)))
            .border_1()
            .border_color(rgb(if self.comment_focused(window, cx) {
                p.focus
            } else {
                p.line
            }))
            .child(self.comment.clone())
    }

    /// One of the card's buttons, which says `button.label` and tells
    /// `report` when it is clicked or activated with Enter or Space. A
    /// disabled button takes no focus and reports nothing.
    pub(crate) fn action(&self, button: Button, p: Palette, report: &Report, cx: &App) -> Stateful<Div> {
        let Button {
            stop,
            id,
            label,
            enabled,
            ink,
        } = button;
        let waiting = ink.filter(|_| matches!(stop, Stop::Confirm | Stop::Open) && self.pasting(cx));
        let selector = id.clone();
        let button = div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::Button)
            .aria_label(label.clone())
            .relative()
            .flex_none()
            .h(fit::control(p))
            .px(px(9.))
            .rounded(px(tokens::RADIUS_S))
            .flex()
            .items_center()
            .text_size(p.interface.px(tokens::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .border_1()
            .border_color(transparent_black())
            .focus(tokens::button_focus(p))
            .map(|button| match waiting {
                None => button.child(label),
                Some(ink) => button
                    .aria_description("Pasting text…")
                    .child(div().opacity(0.).child(label))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("clock", ink, 15.)),
                    ),
            });
        if enabled {
            activate(
                button.track_focus(&self.handle(stop, cx)).cursor_pointer(),
                event_for(stop),
                report,
            )
        } else {
            button.aria_disabled(true).opacity(0.5)
        }
    }

    /// `element`, made one of the card's stops: it takes the keyboard at
    /// `stop`, but not from a pointer press, and tells `report` when it is
    /// clicked or activated with Enter or Space.
    pub(crate) fn stop(&self, element: Stateful<Div>, stop: Stop, report: &Report, cx: &App) -> Stateful<Div> {
        activate(
            element
                .track_focus(&self.handle(stop, cx))
                .on_mouse_down(MouseButton::Left, keyboard_only)
                .cursor_pointer(),
            event_for(stop),
            report,
        )
    }

    /// The whole card, as both hosts show it.
    pub(crate) fn render(
        &self,
        mut card: Card,
        p: Palette,
        window: &Window,
        cx: &mut App,
        report: Report,
    ) -> Stateful<Div> {
        if let Some(status) = self.comment.read(cx).comment_paste_status() {
            card.actions.hint = status.into();
        }
        card.actions.enabled &= !self.pasting(cx);
        let fit = card.fit(p);
        let parts = card.parts();
        let keys = Keys {
            destination: card.destination.is_some(),
            attach: parts.attach,
            choosing: card.chooser.is_some(),
            ..Keys::for_parts(&parts)
        };
        let hint_apart = card.actions.hint_apart();
        let Card {
            excerpt,
            code_language,
            source,
            destination,
            notice,
            chooser,
            attach,
            pictures,
            actions,
            mark,
            width,
            room,
            tallest,
        } = card;
        let mut body = div()
            .id("quote-card")
            .role(Role::Dialog)
            .aria_label("Quote")
            .w(px(width))
            .max_h(px(room))
            .overflow_y_scroll()
            .p(px(fit::PADDING))
            .rounded(px(tokens::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(fit::GAP))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(self.header(code_language, p, &report))
            .children(source.map(|label| source_line(label, p)))
            .children(destination.map(|to| self.destination_row(to, p, &report)))
            .children(notice.map(|notice| {
                div()
                    .id("quote-card-notice")
                    .role(Role::Status)
                    .aria_label(notice)
                    .text_size(p.interface.px(tokens::SMALL))
                    .line_height(fit::line(p))
                    .text_color(rgb(p.text))
                    .child(notice)
            }));
        if let Some(chooser) = chooser {
            body = body.child(chooser);
        } else {
            let shown = !excerpt.is_empty();
            body = body
                .when(shown, |body| {
                    body.child(excerpt::block(
                        &excerpt,
                        fit.excerpt_lines,
                        width - 2. * (fit::PADDING + fit::BORDER),
                        p,
                        window,
                    ))
                })
                .children(attach.map(|attach| self.attach_row(attach, p, &report, cx)))
                .when(!pictures.is_empty(), |body| {
                    body.child(self.pictures(&pictures, width, tallest, p, &report, cx))
                })
                .child(
                    self.field(p, window, cx)
                        .debug_selector(|| "quote-card-comment".into())
                        .py(px(fit.inset))
                        .max_h(px(fit.comment + fit.field_frame()))
                        .rounded(px(tokens::RADIUS_M)),
                )
                .when(hint_apart, |body| {
                    body.child(hint(actions.hint.clone(), true, self.hint_ink(p, p.elevated(), cx), p))
                })
                .child(self.footer(actions, mark.as_ref(), p, &report, cx));
        }
        self.keys(body, keys, report, window, cx)
    }

    fn header(&self, code_language: Option<String>, p: Palette, report: &Report) -> Div {
        div()
            .w_full()
            .h(fit::header(p))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .debug_selector(|| "quote-card-title".into())
                            .flex_none()
                            .text_size(p.interface.px(tokens::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child("Quote"),
                    )
                    .children(code_language.map(|language| {
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(tokens::RADIUS_S))
                            .bg(rgb(tokens::block_fill(p)))
                            .font(literal_font(p.mono))
                            .text_size(p.mono.px(tokens::META))
                            .text_color(rgb(p.muted))
                            .child(language)
                    })),
            )
            .child(activate(
                div()
                    .id("quote-card-close")
                    .role(Role::Button)
                    .aria_label("Close quote")
                    .track_focus(&self.close)
                    .on_mouse_down(MouseButton::Left, keyboard_only)
                    .flex_none()
                    .size(px(fit::HEADER))
                    .rounded(px(tokens::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(tokens::button_focus(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(tokens::hover_fill(p))))
                    .child(icon("close", p.muted, 13.)),
                Some(CardEvent::Cancel),
                report,
            ))
    }

    fn destination_row(&self, to: Destination, p: Palette, report: &Report) -> Stateful<Div> {
        let row = div()
            .id("quote-card-destination")
            .role(Role::Button)
            .aria_label(format!("Change destination, {}, {}", to.title, to.detail))
            .aria_keyshortcuts("Control+P")
            .aria_expanded(to.open)
            .track_focus(&self.destination)
            .w_full()
            .flex_none()
            .px(px(9.))
            .py(px(7.))
            .rounded(px(tokens::RADIUS_M))
            .bg(rgb(tokens::block_fill(p)))
            .border_1()
            .border_color(rgb(p.line))
            .focus(tokens::button_focus(p))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |s| s.border_color(rgb(tokens::accent_ink(p))))
            .on_mouse_down(MouseButton::Left, keyboard_only)
            .child(
                div()
                    .debug_selector(|| "quote-card-to".into())
                    .flex_none()
                    .text_size(p.interface.px(tokens::SMALL))
                    .text_color(rgb(p.muted))
                    .child("To"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(p.interface.px(tokens::UI))
                            .line_height(fit::line(p))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .text_ellipsis()
                            .child(to.title),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(tokens::SMALL))
                            .line_height(fit::detail_line(p))
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(to.detail),
                    ),
            )
            .child(shortcut("Ctrl+P", p))
            .child(icon("chevron-down", p.muted, 12.));
        activate(row, Some(CardEvent::Destination), report)
    }

    fn attach_row(&self, attach: Attach, p: Palette, report: &Report, cx: &App) -> Stateful<Div> {
        let row = div()
            .id("quote-card-attach")
            .role(Role::Button)
            .aria_label(attach.label)
            .aria_keyshortcuts("Control+I")
            .aria_disabled(attach.busy)
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(9.))
            .h(fit::control(p))
            .rounded(px(tokens::RADIUS_S))
            .bg(rgb(tokens::block_fill(p)))
            .border_1()
            .border_color(transparent_black())
            .focus(tokens::button_focus(p))
            .text_size(p.interface.px(tokens::SMALL))
            .text_color(rgb(p.text))
            .child(attach.label)
            .child(shortcut("Ctrl+I", p));
        if attach.busy {
            row.opacity(0.5)
        } else {
            activate(
                row.track_focus(&self.handle(Stop::Attach, cx))
                    .on_mouse_down(MouseButton::Left, keyboard_only)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(tokens::hover_fill(p)))),
                Some(CardEvent::Attach),
                report,
            )
        }
    }

    fn pictures(&self, pictures: &[Picture], width: f32, tallest: f32, p: Palette, report: &Report, cx: &App) -> Div {
        let ((w, h), _) = fit::pictures(pictures.len(), width, tallest, p);
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(pictures.iter().map(|picture| {
                let id = picture.id;
                let remove = div()
                    .id(SharedString::from(format!("quote-card-picture-remove-{id}")))
                    .role(Role::Button)
                    .aria_label(format!("Remove image {id}"))
                    .track_focus(&self.handle(Stop::Picture(id), cx))
                    .absolute()
                    .top(px(3.))
                    .right(px(3.))
                    .size(px(22.))
                    .rounded_full()
                    .bg(rgba(0x0000_00b0))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(tokens::button_focus(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon("close", 0xffff_ffff, 10.));
                div()
                    .id(("quote-card-picture", id))
                    .role(Role::Image)
                    .aria_label(format!("{} · {} × {}", picture.label, picture.width, picture.height))
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(tokens::RADIUS_S))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.canvas))
                    .child(
                        img(picture.render.clone())
                            .size_full()
                            .aspect_ratio((w - 2.) / (h - 2.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(activate(remove, Some(CardEvent::RemovePicture(id)), report))
            }))
    }

    fn footer(&self, actions: Actions, mark: Option<&Mark>, p: Palette, report: &Report, cx: &App) -> Div {
        let apart = actions.hint_apart();
        let Actions {
            confirm,
            open,
            enabled,
            hint: words,
        } = actions;
        let marked = |button: Stateful<Div>, id: &'static str| button.children(mark.map(|mark| mark(id.into())));
        let primary = |button: Stateful<Div>, live: bool| {
            button
                .px(px(11.))
                .bg(rgb(p.accent))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.on_accent))
                .focus(move |s| s.border_dashed().border_color(rgb(p.on_accent)))
                .when(live, |button| button.hover(|s| s.opacity(0.9)))
        };
        let outlined = |button: Stateful<Div>, live: bool| {
            button
                .border_color(rgb(p.line))
                .text_color(rgb(p.text))
                .when(live, |button| button.hover(move |s| s.bg(rgb(tokens::hover_fill(p)))))
        };
        let cancel = outlined(
            self.action(Button::new(Stop::Cancel, "quote-card-cancel", "Cancel"), p, report, cx),
            true,
        );
        let confirm = self.action(
            Button::new(Stop::Confirm, "quote-card-confirm", confirm)
                .enabled(enabled)
                .ink(if open.is_some() { p.text } else { p.on_accent }),
            p,
            report,
            cx,
        );
        let confirm = if open.is_some() {
            outlined(confirm, enabled)
        } else {
            primary(confirm, enabled)
        };
        div()
            .w_full()
            .min_h(fit::action_row(p))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .when(!apart, |row| {
                row.child(hint(words, false, self.hint_ink(p, p.elevated(), cx), p))
            })
            .when(apart, Styled::justify_end)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(marked(cancel, "quote-card-cancel"))
                    .child(marked(confirm, "quote-card-confirm").aria_keyshortcuts("Enter"))
                    .children(open.map(|label| {
                        let button = self.action(
                            Button::new(Stop::Open, "quote-card-open", label)
                                .enabled(enabled)
                                .ink(p.on_accent),
                            p,
                            report,
                            cx,
                        );
                        marked(primary(button, enabled), "quote-card-open").aria_keyshortcuts("Control+Enter")
                    })),
            )
    }
}

fn hint(words: SharedString, apart: bool, ink: u32, p: Palette) -> Stateful<Div> {
    div()
        .id("quote-card-hint")
        .debug_selector(|| "quote-card-hint".into())
        .role(Role::Status)
        .aria_label(words.clone())
        .min_w_0()
        .when(apart, Styled::w_full)
        .when(!apart, |hint| hint.flex_1().line_clamp(2).text_ellipsis())
        .text_size(p.interface.px(tokens::META))
        .line_height(fit::hint_line(p))
        .text_color(rgb(ink))
        .child(words)
}

fn source_line(label: String, p: Palette) -> Stateful<Div> {
    div()
        .id("quote-card-source")
        .role(Role::Label)
        .aria_label(format!("Source, {label}"))
        .flex_none()
        .text_size(p.interface.px(tokens::SMALL))
        .line_height(fit::line(p))
        .text_color(rgb(p.muted))
        .debug_selector(|| "quote-card-source".into())
        .child(format!("From {label}"))
}

fn shortcut(keys: &'static str, p: Palette) -> Div {
    div()
        .flex_none()
        .font(literal_font(p.mono))
        .text_size(p.mono.px(tokens::META))
        .text_color(rgb(p.muted))
        .child(keys)
}

fn keyboard_only(_: &MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

fn cancel_or_close_menu(comment: &Entity<Composer>, report: &Report, window: &mut Window, cx: &mut App) {
    if comment.read(cx).has_context_menu() {
        comment.update(cx, Composer::close_context_menu);
    } else {
        report(&CardEvent::Cancel, window, cx);
    }
}

fn event_for(stop: Stop) -> Option<CardEvent> {
    match stop {
        Stop::Close => Some(CardEvent::Cancel),
        Stop::Source => Some(CardEvent::OpenSource),
        Stop::Destination => Some(CardEvent::Destination),
        Stop::Attach => Some(CardEvent::Attach),
        Stop::Picture(id) => Some(CardEvent::RemovePicture(id)),
        Stop::Comment => None,
        Stop::Remove => Some(CardEvent::Remove),
        Stop::Cancel => Some(CardEvent::Cancel),
        Stop::Confirm => Some(CardEvent::Confirm { open: false }),
        Stop::Open => Some(CardEvent::Confirm { open: true }),
    }
}

fn activate(button: Stateful<Div>, event: Option<CardEvent>, report: &Report) -> Stateful<Div> {
    let Some(event) = event else {
        return button;
    };
    let (click, key) = (report.clone(), report.clone());
    button
        .on_click(move |press: &ClickEvent, w, cx| {
            if !press.is_keyboard() && press.click_count() <= 1 {
                cx.stop_propagation();
                click(&event, w, cx);
            }
        })
        .on_key_down(move |press: &KeyDownEvent, w, cx| {
            if crowbar_ui::is_activate_key(press) {
                cx.stop_propagation();
                key(&event, w, cx);
            }
        })
}
