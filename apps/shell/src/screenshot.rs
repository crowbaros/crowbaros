// SPDX-License-Identifier: MIT
mod editor;
mod input;
mod menu;
mod notice;
mod picker;
mod pins;
mod quote;
mod view;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use image::RgbaImage;

use crate::{
    capture::{self, FrozenOutput, LastRegion, OutputStatus, Saved, Selection},
    compositor::Target,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    ui::{CAPTURE_LAYER, layer},
};

use crowbar_markup::Document;
use editor::Editor;
pub(crate) use notice::close_notice;
use notice::notice;
use picker::Picker;
pub(crate) use pins::lock_pins;

const NO_RECENT: &str = "No recent screenshot";

impl EventEmitter<OutputStatus> for Model {}

fn preview(image: RgbaImage) -> Result<Arc<RenderImage>> {
    crowbar_ui::render_image_from_rgba(image.width(), image.height(), image.into_raw()).context("Empty screenshot")
}

enum Source {
    Display(Target, Arc<FrozenOutput>),
    Preview(Box<Saved>),
}

struct Frame {
    source: Source,
    preview: Arc<RenderImage>,
}

impl Frame {
    fn capture(target: Target) -> Result<Self> {
        let captured =
            crowbar_actions::screencopy::capture_output(&target.output).context("Could not capture the display")?;
        Self::from_bgra(target, captured.width, captured.height, captured.bgra)
    }

    fn from_bgra(target: Target, width: u32, height: u32, bgra: Vec<u8>) -> Result<Self> {
        let preview = crowbar_ui::render_image_from_bgra(width, height, bgra).context("Empty screenshot")?;
        let frozen = FrozenOutput::from_bgra(preview.clone(), (f64::from(target.width), f64::from(target.height)))
            .context("Empty display")?;
        Ok(Self {
            source: Source::Display(target, Arc::new(frozen)),
            preview,
        })
    }

    #[cfg(test)]
    fn from_pixels(target: Target, rgba: RgbaImage) -> Result<Self> {
        let (width, height) = rgba.dimensions();
        let mut bgra = rgba.into_raw();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        Self::from_bgra(target, width, height, bgra)
    }

    fn edit(previous: Box<Saved>) -> Result<Self> {
        let image = previous.document.picture.render()?;
        Ok(Self {
            source: Source::Preview(previous),
            preview: preview(Arc::unwrap_or_clone(image))?,
        })
    }
}

fn overlay(model: &Model) -> Option<WindowHandle<Overlay>> {
    model
        .screenshot_editor
        .as_ref()
        .and_then(AnyWindowHandle::downcast)
        .or_else(|| model.popover())
}

pub(crate) fn close_editor(model: &Entity<Model>, cx: &mut App) {
    if let Some(editor) = model.update(cx, |m, _| m.screenshot_editor.take())
        && let Some(view) = editor.downcast::<Overlay>()
    {
        let _ = view.update(cx, Overlay::close);
    }
}

pub(crate) fn start(model: &Entity<Model>, cx: &mut App) {
    request(model, false, cx);
}

pub(crate) fn edit_last(model: &Entity<Model>, cx: &mut App) {
    request(model, true, cx);
}

fn request(model: &Entity<Model>, recall: bool, cx: &mut App) {
    let m = model.read(cx);
    if m.snapshot.locked || m.pending_screenshot.is_some() {
        return;
    }
    if let Some(overlay) = overlay(m)
        && let Ok(view) = overlay.read(cx)
    {
        if !view.busy && matches!(view.screen, Screen::Pick(..)) {
            if recall {
                let _ = overlay.update(cx, |view, w, cx| view.recall(0, w, cx));
            } else {
                close_active_popover(model, cx);
            }
        }
        return;
    }
    let previous = if recall {
        let Some(saved) = m.screenshots.recent().first() else {
            close_active_popover(model, cx);
            notice::status(model, NO_RECENT, cx);
            return;
        };
        Some(Box::new(saved.clone()))
    } else {
        None
    };
    let compositor = m.compositor.clone();
    if m.screenshot_editor.is_some() {
        model.update(cx, |m, _| m.screenshot_editor = None);
    }
    close_active_popover(model, cx);
    close_notice(model, cx);
    let work = cx.background_executor().spawn(async move {
        let target = compositor.adapter()?.prepare_screenshot()?;
        match previous {
            Some(saved) => Frame::edit(saved),
            None => Frame::capture(target),
        }
    });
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
                if recall {
                    notice::status(&owner, "Editor unavailable", cx);
                } else {
                    notice(&owner, None, cx);
                }
            }
        });
    });
    model.update(cx, |m, _| m.pending_screenshot = Some(task));
}

enum Screen {
    Pick(Box<Picker>, Arc<FrozenOutput>),
    Edit(Box<Editor>),
}

const SHORTCUT_HEIGHT: f32 = 26.;

enum Sheet {
    Shortcuts(ScrollHandle),
    Modes(picker::Mode),
    Recents(usize),
    Edit {
        menu: menu::EditMenu,
        cursor: Option<menu::Choice>,
        hover: Option<editor::Tool>,
    },
}

pub(crate) struct Overlay {
    _output: Subscription,
    model: Entity<Model>,
    screen: Screen,
    previous: Option<Box<Saved>>,
    pin: Option<pins::Reference>,
    origin: (u32, u32),
    preview: Arc<RenderImage>,
    focus: FocusHandle,
    sheet: Option<Sheet>,
    repeat_key: Option<Keystroke>,
    require_fresh_press: bool,
    busy: bool,
    error: Option<&'static str>,
    empty_recall: Option<Task<()>>,
    rendering: bool,
    dirty: bool,
}

fn editor(document: Document, model: &Model) -> Box<Editor> {
    let mut editor = Box::new(Editor::new(document));
    if let Some(color) = model.screenshots.ink {
        editor.sample(color);
    }
    if let Some(width) = model.screenshots.width {
        editor.width = width;
    }
    editor
}

fn open(model: &Entity<Model>, frame: Frame, cx: &mut App) -> Result<()> {
    open_with_pin(model, frame, None, cx)
}

fn open_with_pin(model: &Entity<Model>, frame: Frame, pin: Option<pins::Reference>, cx: &mut App) -> Result<()> {
    let owner = model.clone();
    let editing = matches!(frame.source, Source::Preview(_));
    let editing_pin = pin.is_some();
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
            let (screen, previous) = match frame.source {
                Source::Display(target, frozen) => {
                    let pointer = target.pointer.unwrap_or_else(|| coords(&target, w.mouse_position(), w));
                    (Screen::Pick(Box::new(Picker::new(target, pointer)), frozen), None)
                }
                Source::Preview(mut saved) => {
                    let model = owner.read(cx);
                    saved.refresh_output(model.screenshots.recent());
                    (Screen::Edit(editor(saved.document.clone(), model)), Some(saved))
                }
            };
            cx.new(|cx| Overlay {
                _output: cx.subscribe(&owner, |view: &mut Overlay, _, status: &OutputStatus, _| {
                    if let Some(previous) = &mut view.previous {
                        status.apply(previous);
                    }
                }),
                model: owner,
                screen,
                origin: previous.as_ref().map_or((0, 0), |saved| saved.origin),
                previous,
                pin,
                preview: frame.preview,
                focus,
                sheet: None,
                repeat_key: None,
                require_fresh_press: false,
                busy: false,
                error: None,
                empty_recall: None,
                rendering: false,
                dirty: false,
            })
        },
    )?;
    model.update(cx, |m, _| {
        if editing {
            m.screenshot_editor = Some(view.into());
        } else {
            m.active_popover = Some(ActivePopover::new(view));
        }
    });
    log::info!("SHELL screenshot open=true");
    if editing_pin {
        close_notice(model, cx);
    }
    if editing {
        log::info!("SHELL screenshot edit=true");
    }
    Ok(())
}

impl Popover for Overlay {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.model.update(cx, |m, _| {
            if m.screenshot_editor == Some(w.window_handle()) {
                m.screenshot_editor = None;
            }
        });
        cx.drop_image(self.preview.clone(), Some(w));
        w.remove_window();
        log::info!("SHELL screenshot open=false");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    Draft,
    Pin,
    Ask,
    Copy,
    Save,
    Both,
}

impl Saved {
    fn remember_export(&self, model: &Entity<Model>, pin: Option<&pins::Reference>, cx: &mut App) {
        model.update(cx, |m, cx| {
            match pin {
                Some(pin) => m.screenshots.replace_version(&pin.version, self),
                None => m.screenshots.remember(self),
            }
            if self.name.is_some() || self.copied.is_some() {
                cx.emit(m.screenshots.update_output(self));
            }
        });
    }

    fn report_output(&self, model: &Entity<Model>, cx: &mut App) {
        model.update(cx, |m, cx| cx.emit(m.screenshots.update_output(self)));
    }

    fn save<T: 'static>(
        &self,
        model: &Entity<Model>,
        success: impl FnOnce(String) -> T + 'static,
        cx: &mut App,
    ) -> Task<Result<T>> {
        let (reply, completion) = async_channel::bounded(1);
        if model.update(cx, |m, _| m.screenshots.begin_save(&self.image, reply)) {
            let launcher = model.read(cx).launcher_client.clone();
            let version = self.image.clone();
            let owner = model.downgrade();
            let work = cx.background_executor().spawn(async move {
                let result = launcher.save_screenshot(&version.bytes);
                (version, result)
            });
            cx.spawn(async move |cx| {
                let (version, result) = work.await;
                if let Err(err) = &result {
                    log::warn!("Saving screenshot: {err}");
                }
                let _ = owner.update(cx, |m, cx| {
                    if let Some(status) = m.screenshots.finish_save(version, result.ok()) {
                        cx.emit(status);
                    }
                });
            })
            .detach();
        }
        cx.spawn(async move |_| {
            completion
                .recv()
                .await?
                .map(success)
                .context("Could not save screenshot")
        })
    }

    fn encode(document: Document, origin: (u32, u32)) -> Result<Self> {
        let pixels = document.picture.render()?;
        Self::from_pixels(document, origin, &pixels)
    }

    fn from_pixels(document: Document, origin: (u32, u32), pixels: &RgbaImage) -> Result<Self> {
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, capture::png(pixels)?));
        let (width, height) = pixels.dimensions();
        let scale = (160. / f64::from(width)).min(112. / f64::from(height)).min(1.);
        let fit = |n| (f64::from(n) * scale).round().max(1.) as u32;
        let thumbnail = preview(image::imageops::thumbnail(pixels, fit(width), fit(height)))?;
        Ok(Self {
            document,
            origin,
            image,
            thumbnail,
            name: None,
            copied: None,
        })
    }

    fn matching_output<'a>(&self, previous: Option<&'a Self>) -> Option<&'a Self> {
        previous.filter(|saved| self.document.picture == saved.document.picture)
    }

    fn reuse_output(&mut self, previous: Option<&Self>) {
        if let Some(previous) = self.matching_output(previous) {
            self.image.clone_from(&previous.image);
            self.thumbnail.clone_from(&previous.thumbnail);
            if self.name.is_none() {
                self.name.clone_from(&previous.name);
            }
            self.copied = self.copied.or(previous.copied);
        }
    }

    fn refresh_output(&mut self, live: &[Self]) {
        if let Some(saved) = live.iter().find(|saved| Arc::ptr_eq(&saved.image, &self.image)) {
            self.name.clone_from(&saved.name);
            self.copied = saved.copied;
        }
    }

    fn copy(&mut self, cx: &mut App) {
        let revision = cx.clipboard_revision();
        cx.write_to_clipboard(ClipboardItem::new_image(&self.image));
        self.copied = Some(cx.clipboard_revision() != revision || cx.clipboard_mime_types().is_none());
    }
}

impl Overlay {
    fn set_sheet(&mut self, sheet: Option<Sheet>) {
        self.repeat_key = None;
        self.sheet = sheet;
    }

    fn active(&self, w: &Window, cx: &App) -> bool {
        let model = self.model.read(cx);
        !model.snapshot.locked && overlay(model).is_some_and(|window| *window == w.window_handle())
    }

    fn edit(&mut self, document: Document, image: Arc<RenderImage>, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.model
            .update(cx, |m, _| m.screenshot_editor = Some(w.window_handle()));
        self.repeat_key = None;
        self.screen = Screen::Edit(editor(document, self.model.read(cx)));
        self.replace_preview(image, w, cx);
        log::info!("SHELL screenshot edit=true");
    }

    fn recall(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.active(w, cx) || !matches!(&self.screen, Screen::Pick(picker, _) if !picker.dragging()) {
            return;
        }
        self.set_sheet(None);
        let Some(saved) = self.model.read(cx).screenshots.recent().get(index).cloned() else {
            self.empty_recall = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(notice::IDLE).await;
                let _ = view.update(cx, |view, cx| {
                    view.empty_recall = None;
                    cx.notify();
                });
            }));
            cx.notify();
            return;
        };
        self.empty_recall = None;
        self.busy = true;
        self.error = None;
        cx.notify();
        let work = cx
            .background_executor()
            .spawn(async move { Frame::edit(Box::new(saved)) });
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |view, w, cx| {
                if !view.active(w, cx) {
                    return;
                }
                view.busy = false;
                if let Ok(Frame {
                    source: Source::Preview(mut saved),
                    preview,
                }) = result
                {
                    saved.refresh_output(view.model.read(cx).screenshots.recent());
                    view.origin = saved.origin;
                    view.edit(saved.document.clone(), preview, w, cx);
                    view.previous = Some(saved);
                } else {
                    view.error = Some("Editor unavailable");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn capture(&mut self, selection: Selection, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Pick(picker, frozen) = &self.screen else {
            return;
        };
        let Some(rect) = frozen.pixel_rect(selection) else {
            return;
        };
        if self.busy || !self.active(w, cx) {
            return;
        }
        if matches!(selection, Selection::Region { .. }) {
            self.model.update(cx, |m, _| {
                m.last_region = Some(LastRegion {
                    output: picker.target.output.clone(),
                    size: (picker.target.width, picker.target.height),
                    selection,
                });
            });
        }
        let frozen = frozen.clone();
        self.empty_recall = None;
        self.origin = (rect.x, rect.y);
        let annotate = picker.annotate;
        let output = if picker.ask { Output::Ask } else { Output::Both };
        let scale = (picker.target.scale_120 as f32 / 120.).clamp(0.25, 4.);
        self.busy = true;
        self.error = None;
        cx.notify();
        let work = cx.background_executor().spawn(async move {
            let document = Document::new(
                frozen.pixels(selection).context("Empty selection")?,
                scale,
                editor::FONT,
            );
            let image = annotate
                .then(|| preview((*document.picture.source).clone()))
                .transpose()?;
            anyhow::Ok((document, image))
        });
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |view, w, cx| {
                if !view.active(w, cx) {
                    return;
                }
                view.busy = false;
                match result {
                    Ok((document, Some(image))) => view.edit(document, image, w, cx),
                    Ok((document, None)) => view.publish(document, output, w, cx),
                    Err(_) => {
                        view.error = Some("Could not prepare the selection. Try again.");
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn quote_selection(&mut self, document: Document, w: &mut Window, cx: &mut Context<Self>) {
        let origin = self.origin;
        let model = self.model.clone();
        let handle = w.window_handle();
        let pin = self.pin.clone();
        let editing_pin = pin.is_some();
        let work = cx.background_executor().spawn(async move {
            let pixels = document.picture.render().ok()?;
            let quote = quote::prepare_pixels(&document, origin, &pixels)?;
            let saved = Saved::from_pixels(document, origin, &pixels).ok()?;
            let image = editing_pin
                .then(|| preview(Arc::unwrap_or_clone(pixels)))
                .transpose()
                .ok()?;
            Some((quote, saved, image))
        });
        cx.spawn(async move |_, cx| {
            let quote = work.await;
            cx.update(|cx| {
                let state = model.read(cx);
                let Some(view) = overlay(state).filter(|v| **v == handle) else {
                    return;
                };
                if state.snapshot.locked {
                    return;
                }
                if let Some((quote, mut saved, image)) = quote {
                    if let Ok(overlay) = view.read(cx) {
                        saved.reuse_output(overlay.previous.as_deref());
                    }
                    if crate::global_quote::show_prepared(&model, &quote, None, cx).is_ok() {
                        if let Some((pin, image)) = pin.as_ref().zip(image) {
                            pin.replace(&saved, image, cx);
                        }
                        saved.remember_export(&model, pin.as_ref(), cx);
                        close_editor(&model, cx);
                        return;
                    }
                }
                let _ = view.update(cx, |view, _, cx| {
                    view.busy = false;
                    view.error = Some("Could not open Quote. Try a smaller selection or ask again.");
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn publish(&mut self, document: Document, output: Output, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.active(w, cx) {
            return;
        }
        if output == Output::Pin
            && let Some(pin) = &self.pin
            && pin.keep_history(&document, cx)
        {
            self.close(w, cx);
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        if output == Output::Ask {
            self.quote_selection(document, w, cx);
            return;
        }
        let origin = self.origin;
        let selection =
            matches!(self.screen, Screen::Pick(..)).then(|| (document.picture.source.clone(), document.scale));
        let pinning = output == Output::Pin || self.pin.is_some();
        let encode = cx.background_executor().spawn(async move {
            if pinning {
                let pixels = document.picture.render()?;
                let saved = Saved::from_pixels(document, origin, &pixels)?;
                anyhow::Ok((saved, Some(preview(Arc::unwrap_or_clone(pixels))?)))
            } else {
                Saved::encode(document, origin).map(|saved| (saved, None))
            }
        });
        cx.spawn_in(w, async move |view, cx| {
            let mut result = encode.await;
            if matches!(output, Output::Save | Output::Both)
                && let Ok((mut saved, image)) = result
            {
                let Ok(Some(save)) = view.update_in(cx, |view, w, cx| {
                    view.active(w, cx).then(|| {
                        let version = saved.matching_output(view.previous.as_deref()).unwrap_or(&saved);
                        version.save(&view.model, std::convert::identity, cx)
                    })
                }) else {
                    return;
                };
                result = save.await.map(|name| {
                    saved.name = Some(name);
                    (saved, image)
                });
            }
            let recovery = if result.is_err()
                && let Some((pixels, scale)) = selection
            {
                cx.background_executor()
                    .spawn(async move {
                        Some((
                            preview((*pixels).clone()).ok()?,
                            Document::new(pixels, scale, editor::FONT),
                        ))
                    })
                    .await
            } else {
                None
            };
            let _ = view.update_in(cx, |view, w, cx| {
                if !view.active(w, cx) {
                    return;
                }
                match result {
                    Ok((mut saved, image)) => {
                        if matches!(output, Output::Copy | Output::Both) {
                            saved.copy(cx);
                        }
                        saved.reuse_output(view.previous.as_deref());
                        if let Some(image) = image {
                            let replaced = view
                                .pin
                                .as_ref()
                                .is_some_and(|pin| pin.replace(&saved, image.clone(), cx));
                            if !replaced
                                && output == Output::Pin
                                && pins::show(&view.model, &saved, image, w, cx).is_err()
                            {
                                view.busy = false;
                                view.error = Some("Could not pin. Try again or save the screenshot.");
                                cx.notify();
                                return;
                            }
                        }
                        saved.remember_export(&view.model, view.pin.as_ref(), cx);
                        view.close(w, cx);
                        if output != Output::Pin {
                            notice(&view.model, Some(saved), cx);
                        }
                    }
                    Err(err) => {
                        log::warn!("Exporting screenshot: {err}");
                        view.busy = false;
                        if let Some((image, document)) = recovery {
                            view.edit(document, image, w, cx);
                        }
                        view.error = Some(match output {
                            Output::Pin => "Could not pin. Try again.",
                            Output::Copy => "Could not copy. Try again.",
                            Output::Ask => "Could not open Quote. Try again.",
                            Output::Draft => "Could not keep the edit. Try again.",
                            Output::Save | Output::Both => "Could not save. Retry or choose Copy.",
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn replace_preview(&mut self, image: Arc<RenderImage>, w: &mut Window, cx: &mut Context<Self>) {
        cx.drop_image(std::mem::replace(&mut self.preview, image), Some(w));
        cx.notify();
    }

    fn redraw(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &self.screen else { return };
        cx.notify();
        if self.rendering {
            self.dirty = true;
            return;
        }
        self.rendering = true;
        self.dirty = false;
        let picture = editor.picture().clone();
        let work = cx
            .background_executor()
            .spawn(async move { preview(Arc::unwrap_or_clone(picture.render()?)) });
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |view, w, cx| {
                if !view.active(w, cx) {
                    return;
                }
                view.rendering = false;
                match result {
                    Ok(image) => view.replace_preview(image, w, cx),
                    Err(_) => {
                        view.error = Some("Could not draw the edit. Undo and try again.");
                        cx.notify();
                    }
                }
                if view.dirty {
                    view.redraw(w, cx);
                }
            });
        })
        .detach();
    }
}

fn coords(target: &Target, p: Point<Pixels>, w: &Window) -> (f64, f64) {
    target
        .lasso_view(input::window_size(w))
        .logical(crowbar_markup::Point::from_xy(p.x.into(), p.y.into()))
}
