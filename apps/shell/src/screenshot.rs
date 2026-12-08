// SPDX-License-Identifier: MIT
//! The person's screenshot overlay. Capture precedes mapping the layer, so
//! every selection is made against the same pixels and excludes its controls.
use std::{process::Command, sync::Arc, time::Duration};

use crate::capture::{FrozenOutput, Selection};
use crate::ui::{
    ActivePopover, CAPTURE_LAYER, Close, Model, Open, clear_active_popover_if, close_active_popover, layer, with_margin,
};
use anyhow::{Context as _, Result, ensure};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct Target {
    output: String,
    width: i32,
    height: i32,
    scale_120: u32,
    windows: Vec<[i32; 4]>,
}

impl Target {
    fn window_at(&self, (x, y): (f64, f64)) -> Option<Selection> {
        self.windows.iter().find_map(|&[l, t, w, h]| {
            let (l, t, r, b) = (
                f64::from(l),
                f64::from(t),
                f64::from(l) + f64::from(w),
                f64::from(t) + f64::from(h),
            );
            (x >= l && y >= t && x < r && y < b).then_some(Selection::Window {
                top_left: (l, t),
                bottom_right: (r, b),
            })
        })
    }
}

struct Frame {
    target: Target,
    preview: Arc<RenderImage>,
    frozen: Arc<FrozenOutput>,
}

impl Frame {
    fn capture(target: Target) -> Result<Self> {
        let scale = (f64::from(target.scale_120) / 120.).to_string();
        let result = Command::new("timeout")
            .args(["10", "grim", "-l", "1", "-s", &scale, "-o", &target.output, "-"])
            .env_remove("WAYLAND_SOCKET")
            .output()
            .context("Starting grim")?;
        ensure!(result.status.success(), "Could not capture the display");
        let rgba = image::load_from_memory_with_format(&result.stdout, image::ImageFormat::Png)?.into_rgba8();
        drop(result);
        let (width, height) = rgba.dimensions();
        let preview =
            crowbar_ui::render_image_from_rgba(width, height, rgba.as_raw().clone()).context("Empty display")?;
        let frozen =
            FrozenOutput::new(rgba, (f64::from(target.width), f64::from(target.height))).context("Empty display")?;
        Ok(Self {
            target,
            preview,
            frozen: Arc::new(frozen),
        })
    }
}

pub(crate) fn start(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    if m.snapshot.locked
        || m.pending_screenshot.is_some()
        || matches!(m.active_popover, Some(ActivePopover::Screenshot(view)) if view.read(cx).is_ok())
    {
        return;
    }
    let compositor = m.compositor.clone();
    close_active_popover(model, cx);
    close_notice(model, cx);
    let work = cx
        .background_executor()
        .spawn(async move { Frame::capture(compositor.adapter()?.prepare_screenshot()?) });
    let owner = model.clone();
    let task = cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            owner.update(cx, |m, _| m.pending_screenshot = None);
            if owner.read(cx).snapshot.locked || owner.read(cx).active_popover.is_some() {
                return;
            }
            if let Err(err) = result.and_then(|frame| open(&owner, frame, cx)) {
                log::warn!("Opening screenshot: {err}");
                notice(&owner, None, cx);
            }
        });
    });
    model.update(cx, |m, _| m.pending_screenshot = Some(task));
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Region,
    Window,
    Display,
}

pub(crate) struct Overlay {
    model: Entity<Model>,
    frame: Frame,
    focus: FocusHandle,
    mode: Mode,
    start: Option<(f64, f64)>,
    pointer: (f64, f64),
    region_end: Option<(f64, f64)>,
    dragging: bool,
    busy: bool,
    error: bool,
}

fn open(model: &Entity<Model>, frame: Frame, cx: &mut App) -> Result<()> {
    let owner = model.clone();
    let view = cx.open_window(
        layer(
            CAPTURE_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|_| Overlay {
                model: owner,
                frame,
                focus,
                mode: Mode::Region,
                start: None,
                pointer: coords(w.mouse_position()),
                region_end: None,
                dragging: false,
                busy: false,
                error: false,
            })
        },
    )?;
    model.update(cx, |m, _| m.active_popover = Some(ActivePopover::Screenshot(view)));
    log::info!("SHELL screenshot open=true");
    Ok(())
}

impl Overlay {
    pub(crate) fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, |p| matches!(p, ActivePopover::Screenshot(_)), cx);
        cx.drop_image(self.frame.preview.clone(), Some(w));
        w.remove_window();
        log::info!("SHELL screenshot open=false");
    }
    fn selection(&self) -> Option<Selection> {
        match self.mode {
            Mode::Display => Some(Selection::Display),
            Mode::Window => self.frame.target.window_at(self.pointer),
            Mode::Region => Some(Selection::Region {
                start: self.start?,
                end: self.region_end?,
            }),
        }
    }
    fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection() else {
            return;
        };
        if self.busy || self.model.read(cx).snapshot.locked || self.frame.frozen.pixel_rect(selection).is_none() {
            return;
        }
        self.busy = true;
        self.error = false;
        cx.notify();
        let frame = self.frame.frozen.clone();
        let launcher = self.model.read(cx).launcher_client.clone();
        let work = cx.background_executor().spawn(async move {
            let png = frame.png(selection)?.context("Empty selection")?;
            let name = launcher.save_screenshot(&png)?;
            anyhow::Ok((name, png))
        });
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |view, w, cx| match result {
                Ok((name, png)) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, png)));
                    view.close(w, cx);
                    notice(&view.model, Some(name), cx);
                }
                Err(err) => {
                    log::warn!("Saving screenshot: {err}");
                    view.busy = false;
                    view.error = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
fn coords(p: Point<Pixels>) -> (f64, f64) {
    (f64::from(f32::from(p.x)), f64::from(f32::from(p.y)))
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let target = &self.frame.target;
        let (width, height) = (target.width as f32, target.height as f32);
        let selected = self.selection();
        let bounds = selected.map(|s| match s {
            Selection::Display => (0., 0., width, height),
            Selection::Window {
                top_left: start,
                bottom_right: end,
            }
            | Selection::Region { start, end } => (
                (start.0.min(end.0) as f32).clamp(0., width),
                (start.1.min(end.1) as f32).clamp(0., height),
                (start.0.max(end.0) as f32).clamp(0., width),
                (start.1.max(end.1) as f32).clamp(0., height),
            ),
        });
        let (l, t, r, b) = bounds.unwrap_or((0., 0., 0., 0.));
        let rect = |x, y, w, h| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h));
        let size = selected.and_then(|s| self.frame.frozen.pixel_rect(s));
        let label = if self.busy {
            "Saving…".into()
        } else if self.error {
            "Could not save. Try again.".into()
        } else if let Some(size) = size {
            format!("{} × {} px", size.width, size.height)
        } else {
            match self.mode {
                Mode::Region => "Drag to select",
                Mode::Window => "Point at a window",
                Mode::Display => "Display",
            }
            .into()
        };
        div()
            .id("screenshot")
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("Screenshot")
            .on_action(cx.listener(|s, _: &Close, w, cx| {
                if !s.busy {
                    s.close(w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &Open, w, cx| s.confirm(w, cx)))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                let mode = match event.keystroke.key.as_str() {
                    "r" => Mode::Region,
                    "w" => Mode::Window,
                    "d" => Mode::Display,
                    _ => return,
                };
                if !s.busy {
                    s.mode = mode;
                    s.dragging = false;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    if s.busy {
                        return;
                    }
                    s.pointer = coords(e.position);
                    if s.mode == Mode::Region {
                        if let (Some(a), Some(b)) = (s.start, s.region_end)
                            && a.0 != b.0
                            && a.1 != b.1
                            && (a.0.min(b.0)..a.0.max(b.0)).contains(&s.pointer.0)
                            && (a.1.min(b.1)..a.1.max(b.1)).contains(&s.pointer.1)
                        {
                            s.confirm(w, cx);
                            return;
                        }
                        s.start = Some(s.pointer);
                        s.region_end = s.start;
                        s.dragging = true;
                    } else {
                        s.confirm(w, cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.busy {
                    return;
                }
                s.pointer = coords(e.position);
                if s.dragging {
                    s.region_end = Some(s.pointer);
                }
                if s.dragging || s.mode == Mode::Window {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, _, cx| {
                    if s.dragging {
                        s.region_end = Some(coords(e.position));
                        s.dragging = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                img(self.frame.preview.clone())
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .children(
                [
                    (0., 0., width, t),
                    (0., b, width, height - b),
                    (0., t, l, b - t),
                    (r, t, width - r, b - t),
                ]
                .into_iter()
                .map(|(x, y, w, h)| rect(x, y, w, h).bg(rgba(0x080d1270))),
            )
            .when(size.is_some(), |el| {
                el.child(rect(l, t, r - l, b - t).border_2().border_color(rgb(p.accent)))
            })
            .child(
                div()
                    .absolute()
                    .top(px(18.))
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("capture-controls")
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .p(px(6.))
                            .rounded(px(10.))
                            .bg(rgb(p.canvas))
                            .text_color(rgb(p.text))
                            .text_size(px(13.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .children(
                                [
                                    (Mode::Region, "Region"),
                                    (Mode::Window, "Window"),
                                    (Mode::Display, "Display"),
                                ]
                                .into_iter()
                                .map(|(mode, name)| {
                                    div()
                                        .id(name)
                                        .px(px(10.))
                                        .py(px(5.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .when(self.mode == mode, |el| {
                                            el.bg(rgb(p.accent)).text_color(rgb(p.on_accent))
                                        })
                                        .child(name)
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if !s.busy {
                                                s.mode = mode;
                                                s.dragging = false;
                                                cx.notify();
                                            }
                                        }))
                                }),
                            )
                            .child(div().px(px(8.)).text_color(rgb(p.muted)).child(label))
                            .child(
                                div()
                                    .id("capture-confirm")
                                    .px(px(8.))
                                    .cursor_pointer()
                                    .child("Capture")
                                    .on_click(cx.listener(|s, _, w, cx| s.confirm(w, cx))),
                            )
                            .child(
                                div()
                                    .id("capture-cancel")
                                    .px(px(8.))
                                    .cursor_pointer()
                                    .child("Cancel")
                                    .on_click(cx.listener(|s, _, w, cx| {
                                        if !s.busy {
                                            s.close(w, cx);
                                        }
                                    })),
                            ),
                    ),
            )
    }
}

pub(crate) struct Notice {
    model: Entity<Model>,
    name: Option<String>,
}

impl Render for Notice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .text_size(px(14.))
            .child(if self.name.is_some() {
                "Screenshot saved"
            } else {
                "Could not capture display"
            })
            .when_some(self.name.clone(), |el, name| {
                el.child(
                    div()
                        .id("open-screenshot")
                        .cursor_pointer()
                        .text_color(rgb(p.accent))
                        .child("Open")
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let launcher = s.model.read(cx).launcher_client.clone();
                            let name = name.clone();
                            cx.background_executor()
                                .spawn(async move {
                                    if let Err(e) = launcher.open_screenshot(&name) {
                                        log::warn!("Opening screenshot: {e}");
                                    }
                                })
                                .detach();
                            s.model.update(cx, |m, _| m.screenshot_notice = None);
                            w.remove_window();
                        })),
                )
            })
    }
}

pub(crate) fn close_notice(model: &Entity<Model>, cx: &mut App) {
    if let Some(view) = model.update(cx, |m, _| m.screenshot_notice.take()) {
        let _ = view.update(cx, |_, w, _| w.remove_window());
    }
}
fn notice(model: &Entity<Model>, name: Option<String>, cx: &mut App) {
    close_notice(model, cx);
    let owner = model.clone();
    let Ok(view) = cx.open_window(
        with_margin(
            layer(
                "capture-notice",
                Layer::Overlay,
                Anchor::BOTTOM,
                260.,
                44.,
                Some(-1.),
                KeyboardInteractivity::None,
            ),
            (px(0.), px(0.), px(78.), px(0.)),
        ),
        move |_, cx| cx.new(|_| Notice { model: owner, name }),
    ) else {
        return;
    };
    model.update(cx, |m, _| m.screenshot_notice = Some(view));
    let model = model.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(5)).await;
        cx.update(|cx| {
            if model.read(cx).screenshot_notice == Some(view) {
                close_notice(&model, cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Selection, Target};
    #[test]
    fn hover_picks_the_frontmost_window_and_excludes_its_far_edges() {
        let t = Target {
            output: "Virtual-1".into(),
            width: 800,
            height: 600,
            scale_120: 150,
            windows: vec![[20, 20, 100, 80], [0, 0, 200, 200]],
        };
        assert!(matches!(
            t.window_at((20., 20.)),
            Some(Selection::Window {
                top_left: (20., 20.),
                ..
            })
        ));
        assert!(matches!(
            t.window_at((120., 20.)),
            Some(Selection::Window { top_left: (0., 0.), .. })
        ));
        assert!(t.window_at((300., 80.)).is_none());
    }
}
