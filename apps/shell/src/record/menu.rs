// SPDX-License-Identifier: MIT
use crowbar_protocol::recorder::Source;
use crowbar_ui::{FocusPool, Icon, is_activate_key};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{camera, look_for_cameras, mark, tell};
use crate::{
    capture_ui::menu_item,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    recorder::{Form, Input, Run, Spot, Watching},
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
    Camera,
    MoveCamera,
    Discard,
}

impl Item {
    const EVERY: [Self; 6] = [
        Self::Stop,
        Self::Pause,
        Self::Microphone,
        Self::Camera,
        Self::MoveCamera,
        Self::Discard,
    ];
}

/// How far an arrow moves the camera, and with Shift.
const STEP: f32 = 10.;
const STRIDE: f32 = 60.;
/// How much + and − change its size.
const GROWTH: f32 = 16.;

/// The rows there are. The camera has none where the machine has no camera. The Agent's recording
/// cannot be paused or have the camera, and its microphone is only ever turned off.
fn items(m: &Model) -> Vec<Item> {
    let flow = &m.recording.flow;
    if let Some(run) = flow.run().filter(|run| run.by_agent) {
        let microphone = (run.microphone == Source::On).then_some(Item::Microphone);
        return [Item::Stop]
            .into_iter()
            .chain(microphone)
            .chain([Item::Discard])
            .collect();
    }
    let watching = flow.camera();
    let camera = (watching.is_some() || !m.recording.camera.there.is_empty()).then_some(Item::Camera);
    let moves = (watching == Some(Watching::On)).then_some(Item::MoveCamera);
    [Item::Stop, Item::Pause, Item::Microphone]
        .into_iter()
        .chain(camera)
        .chain(moves)
        .chain([Item::Discard])
        .collect()
}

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
            look_for_cameras(model, cx);
            mark::refresh(model, cx);
        }
        Err(error) => log::error!("Opening the recording menu: {error}"),
    }
}

/// Closes the menu once there is no recording it can do anything to. A row that goes, or the keys
/// that move the camera, leave the keyboard to the camera's row.
pub(super) fn sync(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    let Some(menu) = m.popover::<Menu>() else {
        return;
    };
    if m.recording.flow.run().is_none() || m.recording.flow.is_locked() {
        return close_active_popover(model, cx);
    }
    let placed = m.recording.camera.placing && m.recording.flow.camera() != Some(Watching::On);
    if placed {
        model.update(cx, |m, _| m.recording.camera.placing = false);
    }
    let _ = menu.update(cx, |menu, w, cx| {
        let items = items(menu.model.read(cx));
        let has_keys = |item: &Item| menu.items.get(item).is_some_and(|handle| handle.is_focused(w));
        let gone = Item::EVERY.iter().any(|item| has_keys(item) && !items.contains(item));
        if placed || gone {
            let to = items.into_iter().find(|item| *item == Item::Camera);
            w.focus(&menu.items.handle(to.unwrap_or(Item::Stop), cx), cx);
        }
        cx.notify();
    });
}

struct Words {
    name: String,
    icon: Icon,
    keys: Option<&'static [&'static str]>,
}

fn words(item: Item, run: Run, watching: Option<Watching>) -> Words {
    let (name, icon, keys): (&str, _, _) = match item {
        Item::Stop => ("Stop and save", Icon::Check, Some(&["Super", "Print"][..])),
        Item::Pause if run.paused => ("Resume", Icon::Video, None),
        Item::Pause => ("Pause", Icon::Pause, None),
        Item::Microphone if run.by_agent => ("Turn microphone off", Icon::MicrophoneOff, None),
        Item::Microphone => match run.microphone {
            Source::On => ("Microphone", Icon::Microphone, None),
            Source::Off => ("Microphone", Icon::MicrophoneOff, None),
            Source::Lost => ("Microphone lost. Try again", Icon::MicrophoneOff, None),
        },
        Item::Camera => match watching {
            Some(Watching::Lost) => ("Camera lost. Try again", Icon::CameraOff, None),
            Some(_) => ("Camera", Icon::Camera, None),
            None => ("Camera", Icon::CameraOff, None),
        },
        Item::MoveCamera => ("Move camera", Icon::Pointer, None),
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
        model.update(cx, |m, _| m.recording.camera.placing = false);
        cx.defer(move |cx| {
            camera::arrange(&model, |_, _| {}, cx);
            mark::refresh(&model, cx);
        });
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
            Item::Camera => {
                let recording = &self.model.read(cx).recording;
                let camera = &recording.camera;
                let last = camera.chosen.as_ref();
                let is_there = |id: &&String| camera.there.iter().any(|there| there.id == **id);
                let turned_on = match recording.flow.camera() {
                    Some(Watching::Lost) => last,
                    None => last.filter(is_there).or(camera.there.first().map(|there| &there.id)),
                    Some(_) => return self.ask(Input::Camera(None), cx),
                };
                let Some(id) = turned_on else { return };
                Input::Camera(Some(id.clone()))
            }
            Item::MoveCamera => {
                self.model.update(cx, |m, _| m.recording.camera.placing = true);
                w.focus(&self.focus, cx);
                self.move_camera(cx, |_, _| {});
                return;
            }
            Item::Discard => Input::Discard,
        };
        if !matches!(item, Item::Microphone | Item::Camera) {
            self.close(w, cx);
        }
        self.ask(input, cx);
    }

    fn ask(&self, input: Input, cx: &mut App) {
        let model = self.model.clone();
        cx.defer(move |cx| tell(&model, input, cx));
    }

    fn move_camera(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Spot, Size<Pixels>) + 'static) {
        let model = self.model.clone();
        cx.defer(move |cx| camera::arrange(&model, change, cx));
        cx.notify();
    }

    /// A key while the person moves the camera.
    fn place_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let step = px(if key.modifiers.shift { STRIDE } else { STEP });
        let by = match key.key.as_str() {
            "left" => point(-step, px(0.)),
            "right" => point(step, px(0.)),
            "up" => point(px(0.), -step),
            "down" => point(px(0.), step),
            "+" | "=" | "-" | "_" => {
                let growth = px(if matches!(key.key.as_str(), "+" | "=") {
                    GROWTH
                } else {
                    -GROWTH
                });
                self.move_camera(cx, move |spot, area| {
                    spot.resize(spot.bounds(area).size.width + growth, area);
                });
                return cx.stop_propagation();
            }
            _ if is_activate_key(event) => {
                cx.stop_propagation();
                return self.close(w, cx);
            }
            _ => return,
        };
        self.move_camera(cx, move |spot, area| spot.move_to(spot.bounds(area).origin + by, area));
        cx.stop_propagation();
    }

    /// What the person moves the camera with, in place of the menu's rows.
    fn placing(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let at = camera::bounds(self.model.read(cx));
        let place = at.map_or_default(|at| {
            let whole = |length: Pixels| f32::from(length).round();
            format!(
                "Camera {} wide, {} from the left and {} from the top",
                whole(at.size.width),
                whole(at.origin.x),
                whole(at.origin.y)
            )
        });
        let keys = |keys: &'static [&'static str], words: &'static str| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .min_h(p.grow(26.))
                .px(px(7.))
                .children(
                    keys.iter()
                        .map(|key| palette_keycap(key, p).flex_none().whitespace_nowrap()),
                )
                .child(div().flex_1().min_w_0().text_color(rgb(p.muted)).child(words))
        };
        div()
            .id("recording-camera-keys")
            .role(Role::Group)
            .aria_label("Move camera")
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(7.))
                    .py(px(5.))
                    .font_weight(p.interface.emphasis())
                    .child("Move camera"),
            )
            .child(keys(&["←", "↑", "↓", "→"], "Move"))
            .child(keys(&["Shift"], "Move further"))
            .child(keys(&["+", "−"], "Resize"))
            .child(keys(&["Enter"], "Done"))
            .child(
                div()
                    .id("recording-camera-place")
                    .role(Role::Status)
                    .aria_label(place)
                    .h(px(0.)),
            )
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).recording.camera.placing {
            return self.place_key(event, w, cx);
        }
        let items = items(self.model.read(cx));
        let key = &event.keystroke;
        if key.modifiers.modified() && key.modifiers != Modifiers::shift() {
            return;
        }
        let at = items
            .iter()
            .position(|item| self.items.get(item).is_some_and(|handle| handle.is_focused(w)));
        let last = items.len() - 1;
        let to = match (key.key.as_str(), key.modifiers.shift) {
            ("down" | "tab", false) => at.map_or(0, |at| if at == last { 0 } else { at + 1 }),
            ("up", false) | ("tab", true) => at.map_or(last, |at| at.checked_sub(1).unwrap_or(last)),
            ("home", false) => 0,
            ("end", false) => last,
            _ => return,
        };
        if let Some(item) = items.get(to) {
            w.focus(&self.items.handle(*item, cx), cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&mut self, item: Item, run: Run, w: &Window, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let watching = self.model.read(cx).recording.flow.camera();
        let Words { name, icon, keys } = words(item, run, watching);
        let handle = self.items.handle(item, cx);
        let focused = handle.is_focused(w);
        let ink = if item == Item::Discard {
            crowbar_theme::ensure_contrast(p.danger(), p.canvas, 4.5)
        } else {
            p.text
        };
        let on = match item {
            Item::Camera => watching.is_some_and(|watching| watching != Watching::Lost),
            _ => run.microphone == Source::On,
        };
        let switch = matches!(item, Item::Microphone | Item::Camera) && !run.by_agent;
        let row = div()
            .id(format!("recording-{item:?}"))
            .debug_selector(|| format!("{item:?} row"))
            .aria_label(name.clone());
        let row = if switch {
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
            .when(switch && on, |d| d.child(p.icon(Icon::Check, ink, 14.).flex_none()))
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
        let thread = m.recorded_thread();
        let placing = m.recording.camera.placing;
        let rows: Vec<_> = if placing {
            vec![self.placing(p, cx)]
        } else {
            items(m).into_iter().map(|item| self.row(item, run, w, p, cx)).collect()
        };
        let lost = run.desktop_sound == Source::Lost && !placing;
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
                    .role(if placing { Role::Group } else { Role::Menu })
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
                    .children(thread.map(|title| {
                        let told = format!("The Agent is recording for {title}");
                        div()
                            .id("recording-thread")
                            .role(Role::Status)
                            .aria_label(told)
                            .flex_none()
                            .px(px(9.))
                            .py(px(5.))
                            .text_size(p.interface.px(11.5))
                            .text_color(rgb(p.muted))
                            .child("The Agent is recording for")
                            .child(
                                div()
                                    .debug_selector(|| "Thread recorded for".into())
                                    .truncate()
                                    .text_color(rgb(p.text))
                                    .child(title),
                            )
                    }))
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
