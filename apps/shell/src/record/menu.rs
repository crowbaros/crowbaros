// SPDX-License-Identifier: MIT
use crowbar_protocol::recorder::Source;
use crowbar_ui::{FocusPool, Icon, is_activate_key};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{mark, tell};
use crate::{
    capture_ui::menu_item,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    recorder::{Form, Input, Run},
    theme::Palette,
    ui::{Close, RECORDING_MENU_LAYER, display_palette, layer, palette_keycap},
};

const WIDTH: f32 = 252.;
const EDGE: f32 = 6.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    Stop,
    Pause,
    Microphone,
    Discard,
}

const ITEMS: [Item; 4] = [Item::Stop, Item::Pause, Item::Microphone, Item::Discard];

/// What the person can do to the recording that runs, opened from its mark or by
/// Super+Shift+Print.
pub(super) struct Menu {
    model: Entity<Model>,
    form: Form,
    focus: FocusHandle,
    items: FocusPool<Item>,
}

/// Opens the menu of the recording that runs, or closes it.
pub(super) fn toggle(model: &Entity<Model>, cx: &mut App) {
    let open = model.read(cx).popover::<Menu>().is_some();
    let recording = &model.read(cx).recording;
    let runs = recording.flow.run().is_some() && !recording.flow.is_locked();
    if !open && !runs {
        return;
    }
    let shown = recording.marks.first().copied();
    close_active_popover(model, cx);
    if open {
        return;
    }
    let mut options = layer(
        RECORDING_MENU_LAYER,
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        0.,
        0.,
        Some(-1.),
        KeyboardInteractivity::Exclusive,
    );
    options.display_id = shown.and_then(|shown| shown.display);
    let owner = model.clone();
    let opened = cx.open_window(options, move |w, cx| {
        let focus = cx.focus_handle();
        cx.new(|cx| {
            let mut items = FocusPool::new();
            w.focus(&items.handle(Item::Stop, cx), cx);
            Menu {
                model: owner,
                form: shown.map_or(Form::Desktop, |shown| shown.form),
                focus,
                items,
            }
        })
    });
    match opened {
        Ok(view) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(view)));
            log::info!("SHELL recording menu=true");
            mark::refresh(model, cx);
        }
        Err(error) => log::error!("Opening the recording menu: {error}"),
    }
}

/// Closes the menu once there is no recording it can do anything to.
pub(super) fn sync(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    let Some(menu) = m.popover::<Menu>() else {
        return;
    };
    if m.recording.flow.run().is_none() || m.recording.flow.is_locked() {
        close_active_popover(model, cx);
    } else {
        let _ = menu.update(cx, |_, _, cx| cx.notify());
    }
}

struct Words {
    name: String,
    icon: Icon,
    keys: Option<&'static [&'static str]>,
}

fn words(item: Item, run: Run) -> Words {
    let (name, icon, keys): (&str, _, _) = match item {
        Item::Stop => ("Stop and save", Icon::Check, Some(&["Super", "Print"][..])),
        Item::Pause if run.paused => ("Resume", Icon::Video, None),
        Item::Pause => ("Pause", Icon::Pause, None),
        Item::Microphone => match run.microphone {
            Source::On => ("Microphone", Icon::Microphone, None),
            Source::Off => ("Microphone", Icon::MicrophoneOff, None),
            Source::Lost => ("Microphone lost. Try again", Icon::MicrophoneOff, None),
        },
        Item::Discard => ("Discard", Icon::Trash, None),
    };
    Words {
        name: name.to_owned(),
        icon,
        keys,
    }
}

impl Popover for Menu {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
        log::info!("SHELL recording menu=false");
        let model = self.model.clone();
        cx.defer(move |cx| mark::refresh(&model, cx));
    }
}

impl Menu {
    fn activate(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.model.read(cx).recording.flow.run() else {
            return;
        };
        let input = match item {
            Item::Stop => Input::Stop,
            Item::Pause => Input::Pause(!run.paused),
            Item::Microphone => Input::Microphone(run.microphone != Source::On),
            Item::Discard => Input::Discard,
        };
        if item != Item::Microphone {
            self.close(w, cx);
        }
        let model = self.model.clone();
        cx.defer(move |cx| tell(&model, input, cx));
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.modified() && key.modifiers != Modifiers::shift() {
            return;
        }
        let at = ITEMS
            .iter()
            .position(|item| self.items.get(item).is_some_and(|handle| handle.is_focused(w)));
        let last = ITEMS.len() - 1;
        let to = match (key.key.as_str(), key.modifiers.shift) {
            ("down" | "tab", false) => at.map_or(0, |at| if at == last { 0 } else { at + 1 }),
            ("up", false) | ("tab", true) => at.map_or(last, |at| at.checked_sub(1).unwrap_or(last)),
            ("home", false) => 0,
            ("end", false) => last,
            _ => return,
        };
        if let Some(item) = ITEMS.get(to) {
            w.focus(&self.items.handle(*item, cx), cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&mut self, item: Item, run: Run, w: &Window, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let Words { name, icon, keys } = words(item, run);
        let handle = self.items.handle(item, cx);
        let focused = handle.is_focused(w);
        let ink = if item == Item::Discard {
            crowbar_theme::ensure_contrast(p.danger(), p.canvas, 4.5)
        } else {
            p.text
        };
        let on = run.microphone == Source::On;
        let row = div()
            .id(format!("recording-{item:?}"))
            .debug_selector(|| format!("{item:?} row"))
            .aria_label(name.clone());
        let row = if item == Item::Microphone {
            row.role(Role::MenuItemCheckBox).aria_toggled(on.into())
        } else {
            row.role(Role::MenuItem)
        };
        menu_item(row, focused.then_some(&handle), false, p)
            .when(!focused, |d| {
                d.track_focus(&handle).hover(move |s| s.bg(rgb(p.surface)))
            })
            .when(keys.is_some(), |d| d.aria_keyshortcuts("Meta+Print"))
            .min_h(p.grow(32.))
            .px(px(7.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(rgb(ink))
            .child(p.icon(icon, ink, 15.).flex_none())
            .child(div().flex_1().min_w_0().child(name))
            .children(
                keys.into_iter()
                    .flatten()
                    .map(|key| palette_keycap(key, p).flex_none().whitespace_nowrap()),
            )
            .when(item == Item::Microphone && on, |d| {
                d.child(p.icon(Icon::Check, ink, 14.).flex_none())
            })
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, w, cx| {
                if is_activate_key(event) {
                    cx.stop_propagation();
                    view.activate(item, w, cx);
                }
            }))
            .on_click(cx.listener(move |view, event: &ClickEvent, w, cx| {
                if !event.is_keyboard() && event.click_count() <= 1 {
                    view.activate(item, w, cx);
                }
            }))
    }
}

impl Render for Menu {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let display = w.viewport_size();
        let m = self.model.read(cx);
        let p = display_palette(m.palette(), display.width.into());
        let Some(run) = m.recording.flow.run() else {
            return div().id("recording-menu-gone");
        };
        let under = mark::bounds(m, self.form, display.width, p);
        let width = p.grow(WIDTH).min(display.width - px(2. * EDGE)).max(px(1.));
        let left = (under.center().x - width / 2.).clamp(px(EDGE), (display.width - width - px(EDGE)).max(px(EDGE)));
        let top = (under.bottom() + px(EDGE)).min(display.height);
        let rows: Vec<_> = ITEMS.map(|item| self.row(item, run, w, p, cx)).into_iter().collect();
        let lost = run.desktop_sound == Source::Lost;
        div()
            .id("recording-menu-backdrop")
            .key_context("RecordingMenu")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font(p.interface.font())
            .text_size(p.interface.px(12.5))
            .line_height(p.interface.line(17.))
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|view, _: &Close, w, cx| view.close(w, cx)))
            .on_any_mouse_down(cx.listener(|view, _, w, cx| view.close(w, cx)))
            .child(
                div()
                    .id("recording-menu")
                    .debug_selector(|| "Recording menu".into())
                    .role(Role::Menu)
                    .aria_label("Recording")
                    .absolute()
                    .left(left)
                    .top(top)
                    .w(width)
                    .max_h((display.height - top - px(EDGE)).max(px(42.)))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(5.))
                    .rounded(px(10.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.21)))
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .children(rows)
                    .when(lost, |d| {
                        d.child(
                            div()
                                .id("recording-sound-lost")
                                .role(Role::Status)
                                .aria_label("Desktop sound is lost and is recorded again once it is back")
                                .flex_none()
                                .px(px(9.))
                                .py(px(5.))
                                .text_size(p.interface.px(11.5))
                                .text_color(rgb(p.muted))
                                .child("Desktop sound is lost. It is recorded again once it is back."),
                        )
                    }),
            )
    }
}
