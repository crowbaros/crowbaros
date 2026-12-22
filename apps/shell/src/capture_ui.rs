// SPDX-License-Identifier: MIT
//! What the views over a captured display draw with: controls, cards, sheets and keys.
use crowbar_markup::Point as Pt;
use crowbar_theme::typography::TextSize;
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use crate::{theme::Palette, ui::palette_keycap};

const SHORTCUT_HEIGHT: f32 = 26.;
const NARROWEST: f32 = 213.;

pub(crate) fn window_size(w: &Window) -> Pt {
    let size = w.viewport_size();
    Pt::from_xy(size.width.into(), size.height.into())
}

pub(crate) fn position(p: Point<Pixels>) -> Pt {
    Pt::from_xy(p.x.into(), p.y.into())
}

pub(crate) fn cramped(size: Pt, p: Palette) -> bool {
    size.x < f32::from(p.grow(NARROWEST))
}

pub(crate) fn rect(x: f32, y: f32, width: f32, height: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height))
}

pub(crate) fn picture_edge(at: Pt, size: Pt, ink: u32, paper: u32, dashed: bool) -> [Div; 2] {
    let edge = || rect(at.x, at.y, size.x, size.y);
    let line = if dashed {
        edge().border_2().border_dashed()
    } else {
        edge().border_1()
    };
    [edge().border_2().border_color(rgb(paper)), line.border_color(rgb(ink))]
}

/// The root of a view that covers the display.
pub(crate) fn surface(id: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size_full()
        .relative()
        .overflow_hidden()
        .font(p.interface.font())
        .text_size(p.interface.px(13.))
        .text_color(rgb(p.text))
}

pub(crate) fn strip(top: bool) -> Div {
    div()
        .absolute()
        .left_0()
        .w_full()
        .flex()
        .justify_center()
        .when(top, |s| s.top(px(16.)))
        .when(!top, |s| s.bottom(px(16.)))
}

pub(crate) fn card(p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .p(px(6.))
        .bg(rgb(p.canvas))
        .border_1()
        .border_color(rgb(p.line))
        .rounded(px(12.))
        .shadow_md()
}

pub(crate) fn panel(p: Palette) -> Div {
    card(p).on_any_mouse_down(|_, _, cx| cx.stop_propagation())
}

pub(crate) fn status(message: &'static str, size: Pt, p: Palette) -> Div {
    strip(true).top(px((size.y * 0.4).min(78.))).child(
        card(p)
            .id("capture-status")
            .role(Role::Status)
            .aria_label(message)
            .max_w(px((size.x - 12.).max(1.)))
            .px(px(10.))
            .child(message),
    )
}

pub(crate) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: Palette,
    primary: bool,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .debug_selector(|| label.to_string())
        .role(Role::Button)
        .aria_label(label)
        .h(p.grow(32.))
        .px(px(9.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .font_weight(p.interface.emphasis())
        .cursor_pointer()
        .when(primary, |d| d.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
        .when(!primary, |d| d.hover(move |d| d.bg(rgb(p.surface_elevated))))
}

pub(crate) fn help_button(p: Palette) -> Stateful<Div> {
    button("capture-help", "Shortcuts", p, false)
        .aria_keyshortcuts("?")
        .child(p.icon(Icon::Help, p.text, 15.))
}

pub(crate) fn menu_item(item: Stateful<Div>, focus: Option<&FocusHandle>, filled: bool, p: Palette) -> Stateful<Div> {
    item.border_2()
        .border_color(transparent_black())
        .when_some(focus, |d, handle| {
            d.track_focus(handle)
                .border_dashed()
                .border_color(rgb(if filled { p.on_accent } else { p.focus }))
        })
}

pub(crate) fn fresh(event: &ClickEvent) -> bool {
    !event.is_keyboard() && event.click_count() == 1
}

pub(crate) fn asks_for_help(event: &KeyDownEvent) -> bool {
    let Keystroke {
        key,
        key_char,
        modifiers,
        ..
    } = &event.keystroke;
    !event.is_held && (key == "?" || (key == "/" && modifiers.shift) || key_char.as_deref() == Some("?"))
}

/// Lets a held key repeat only while it is the last one pressed here.
#[derive(Default)]
pub(crate) struct Repeat(Option<Keystroke>);

impl Repeat {
    pub(crate) fn allows(&mut self, event: &KeyDownEvent) -> bool {
        if event.is_held {
            return self.0.as_ref() == Some(&event.keystroke);
        }
        self.0 = Some(event.keystroke.clone());
        true
    }

    pub(crate) fn reset(&mut self) {
        self.0 = None;
    }
}

/// Keeps the rest of a double-click on a popup away from what the popup covered.
#[derive(Default)]
pub(crate) struct FreshPress(bool);

impl FreshPress {
    pub(crate) fn require(&mut self) {
        self.0 = true;
    }

    pub(crate) fn is_required(&self) -> bool {
        self.0
    }

    pub(crate) fn refuses(&mut self, event: &MouseDownEvent, stale: bool, covered: bool) -> bool {
        if stale || (!covered && self.0 && event.click_count > 1) {
            return true;
        }
        self.0 &= covered;
        false
    }
}

pub(crate) fn navigate<T: Copy + PartialEq>(rows: &[Vec<T>], cursor: Option<T>, key: &str, reverse: bool) -> Option<T> {
    let prev = matches!(key, "left" | "up" | "end") || (key == "tab" && reverse);
    let first = *rows.first()?.first()?;
    let last = *rows.last()?.last()?;
    match key {
        "home" => return Some(first),
        "end" => return Some(last),
        "up" | "down" | "left" | "right" | "tab" => {}
        _ => return None,
    }
    let Some((row, col)) = rows
        .iter()
        .enumerate()
        .find_map(|(i, r)| r.iter().position(|&c| Some(c) == cursor).map(|j| (i, j)))
    else {
        return Some(if prev { last } else { first });
    };
    if matches!(key, "up" | "down") {
        let next = if prev {
            (row + rows.len() - 1) % rows.len()
        } else {
            (row + 1) % rows.len()
        };
        let targets = &rows[next];
        let x = (2 * col + 1) * targets.len() / (2 * rows[row].len());
        return targets.get(x).copied();
    }
    if prev {
        if col > 0 {
            Some(rows[row][col - 1])
        } else {
            rows[(row + rows.len() - 1) % rows.len()].last().copied()
        }
    } else {
        rows[row]
            .get(col + 1)
            .copied()
            .or_else(|| rows[(row + 1) % rows.len()].first().copied())
    }
}

/// The room a sheet has on this display.
#[derive(Clone, Copy)]
pub(crate) struct SheetRoom {
    pub(crate) narrow: bool,
    pub(crate) compact: bool,
    pub(crate) available: f32,
    padding: f32,
    button: f32,
    heading: f32,
}

impl SheetRoom {
    pub(crate) fn new(size: Pt, p: Palette) -> Self {
        let narrow = size.x < f32::from(p.grow(340.));
        let compact = size.y < f32::from(p.grow(260.)) || narrow;
        let padding = if compact { 5. } else { 9. };
        let button = if compact { 24. } else { 30. };
        let heading = f32::from(p.grow(button));
        let margin = if compact { 12. } else { (size.y * 0.2).min(184.) };
        Self {
            narrow,
            compact,
            available: size.y - margin - 2. * (padding + 1.) - heading - 4.,
            padding,
            button,
            heading,
        }
    }
}

/// A dialog over the display with its name, a Close button and one list.
pub(crate) struct Sheet {
    pub(crate) name: &'static str,
    pub(crate) title: &'static str,
    pub(crate) close: &'static str,
    pub(crate) width: Pixels,
    pub(crate) help: Option<String>,
    pub(crate) scrollable: bool,
    pub(crate) content: Stateful<Div>,
}

impl Sheet {
    pub(crate) fn new(name: &'static str, close: &'static str, width: Pixels, content: Stateful<Div>) -> Self {
        Self {
            name,
            title: name,
            close,
            width,
            help: None,
            scrollable: false,
            content,
        }
    }

    pub(crate) fn view<V: 'static>(
        self,
        size: Pt,
        p: Palette,
        dismiss: fn(&mut V, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Div {
        let room = SheetRoom::new(size, p);
        let header = div()
            .w_full()
            .h(px(room.heading))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .pl(px(5.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .when_some(self.help, |el, help| {
                el.child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .debug_selector(|| help.clone())
                        .child(help),
                )
            })
            .when(self.scrollable, |el| {
                el.child(
                    div()
                        .text_size(p.interface.px(11.5))
                        .text_color(rgb(p.muted))
                        .child("↑↓ Scroll"),
                )
            })
            .child(
                button("close-sheet", self.close, p, false)
                    .size(px(room.button))
                    .px_0()
                    .aria_keyshortcuts("Escape")
                    .child(p.icon(Icon::Close, p.muted, 14.))
                    .on_click(cx.listener(move |view, event, w, cx| {
                        if fresh(event) {
                            dismiss(view, w, cx);
                        }
                    })),
            );
        let body = panel(p)
            .id("capture-sheet")
            .role(Role::Dialog)
            .aria_label(self.name)
            .flex_col()
            .justify_start()
            .w(px((size.x - 12.).clamp(1., self.width.into())))
            .max_h(px((size.y - 12.).max(1.)))
            .p(px(room.padding))
            .child(header)
            .child(self.content);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x080d1266))
            .on_any_mouse_down(cx.listener(move |view, _, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                dismiss(view, w, cx);
            }))
            .child(body)
    }
}

pub(crate) type Shortcut = (&'static str, &'static str);

/// A scrolling list of keys and what each does.
#[derive(Default)]
pub(crate) struct Shortcuts(ScrollHandle);

impl Shortcuts {
    pub(crate) fn key(&self, key: &str, text: TextSize) -> bool {
        let scroll = &self.0;
        let max = scroll.max_offset().y;
        let step = px(text.grow(SHORTCUT_HEIGHT));
        let page = (scroll.bounds().size.height - step).max(step);
        let offset = scroll.offset().y;
        let next = match key {
            "home" => px(0.),
            "end" => -max,
            "up" => offset + step,
            "down" => offset - step,
            "pageup" => offset + page,
            "pagedown" => offset - page,
            _ => return false,
        };
        scroll.set_offset(point(px(0.), next.clamp(-max, px(0.))));
        true
    }

    pub(crate) fn sheet(&self, rows: &'static [Shortcut], size: Pt, p: Palette) -> Sheet {
        let room = SheetRoom::new(size, p);
        let count = (room.available / f32::from(p.grow(SHORTCUT_HEIGHT))).floor().max(1.) as usize;
        let list = div()
            .id("shortcut-list")
            .debug_selector(|| "Shortcut rows".to_owned())
            .w_full()
            .h(p.grow(SHORTCUT_HEIGHT) * count.min(rows.len()) as f32)
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.0)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(rows.iter().enumerate().map(|(index, &(key, text))| {
                div()
                    .id(("shortcut", index))
                    .debug_selector(move || key.to_owned())
                    .role(Role::ListItem)
                    .aria_label(format!("{key}, {text}"))
                    .h(p.grow(SHORTCUT_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(7.))
                    .px(px(5.))
                    .py(px(3.))
                    .text_size(p.interface.px(if room.narrow { 12. } else { 13. }))
                    .child(palette_keycap(key, p).flex_none())
                    .child(div().min_w_0().truncate().child(text))
            }));
        Sheet {
            scrollable: count < rows.len(),
            ..Sheet::new("Shortcuts", "Hide shortcuts", p.grow(360.), list)
        }
    }
}
