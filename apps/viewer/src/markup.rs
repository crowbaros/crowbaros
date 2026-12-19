// SPDX-License-Identifier: MIT
mod input;
mod view;

#[cfg(test)]
mod tests;

use super::*;
use crate::app::{Document, Raster};
use crowbar_markup::{Canvas, Editor, Font, Picture, PixelRect, Point as Pt, Region, Tool, Viewport};
use crowbar_ui::{
    TextInput,
    quote::{self, QuoteOffer, QuoteRegion, QuoteRequest},
};
use image::{ImageEncoder, RgbaImage};

const FONT: Font = Font {
    family: crowbar_ui::FONT_UI,
    bytes: crowbar_ui::MANROPE_REGULAR_TTF,
};
const TOOLS_HEIGHT: f32 = 44.;
const FOOT_HEIGHT: f32 = 44.;

fn canvas_top(w: &Window) -> f32 {
    if w.window_decorations() == gpui::Decorations::Server {
        TOOLS_HEIGHT
    } else {
        crowbar_ui::TITLEBAR_HEIGHT + TOOLS_HEIGHT
    }
}

fn canvas(w: &Window) -> Canvas {
    let size = w.viewport_size();
    let width = f32::from(size.width);
    let top = canvas_top(w);
    let height = (f32::from(size.height) - top - FOOT_HEIGHT).max(1.);
    Canvas {
        center: Pt::from_xy(width / 2., top + height / 2.),
        area: Pt::from_xy((width - 32.).max(1.), (height - 32.).max(1.)),
    }
}

#[derive(Clone, Copy)]
enum Discard {
    LeaveMarkup,
    CloseWindow,
}

type Snapshot = Box<dyn FnOnce() -> Result<quote::QuoteImage, String> + Send>;

pub(crate) struct Markup {
    editor: Editor<Entity<TextInput>>,
    preview: Arc<RenderImage>,
    lasso: bool,
    selecting: bool,
    region: Option<Region>,
    rendering: bool,
    dirty: bool,
    discard: Option<Discard>,
    pub(crate) request: QuoteRequest,
}

impl Raster {
    pub(crate) fn pixels(&self) -> Result<RgbaImage, String> {
        image_document::check_dimensions(self.width, self.height)?;
        let mut rgba = self.image.as_bytes(0).ok_or("No image is visible.")?.to_vec();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        RgbaImage::from_raw(self.width, self.height, rgba).ok_or_else(|| "Incomplete image.".into())
    }
}

impl Markup {
    fn new(raster: Raster, request: QuoteRequest, lasso: bool) -> Result<Self, String> {
        let source = Arc::new(raster.pixels()?);
        let document = crowbar_markup::Document::new(source, 1., FONT);
        Ok(Self {
            editor: Editor::new(document),
            preview: raster.image,
            lasso,
            region: None,
            selecting: false,
            rendering: false,
            dirty: false,
            discard: None,
            request,
        })
    }

    fn edited(&self) -> bool {
        let picture = &self.editor.document.picture;
        *picture != Picture::new(picture.source.clone(), FONT)
    }

    fn selection(&self) -> Option<PixelRect> {
        let crop = self.editor.picture().crop;
        let extent = (f64::from(crop.width), f64::from(crop.height));
        let mut pixels = self.region?.pixels(extent, (crop.width, crop.height))?;
        pixels.x += crop.x;
        pixels.y += crop.y;
        Some(pixels)
    }
}

fn save_copy(path: &Path, pixels: &RgbaImage) -> Result<crowbar_fs::FileTarget, String> {
    if !path.is_absolute() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
        return Err("Choose a new name ending in .png.".into());
    }
    let target = crowbar_fs::FileTarget::inspect(path).map_err(|e| e.to_string())?;
    if target.exists() {
        return Err("That file already exists. Choose a new name for your copy.".into());
    }
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    target.write(&bytes).map_err(|e| e.to_string())
}

fn visual_quote(mut request: QuoteRequest, picture: Picture) -> Result<QuoteRequest, String> {
    let QuoteRequest::Submit { metadata, images, .. } = &mut request;
    let pixels = picture.render().map_err(|e| e.to_string())?;
    metadata.region = picture
        .source_bounds()
        .map(|PixelRect { x, y, width, height }| QuoteRegion { x, y, width, height });
    images.push(quote::png(&pixels, "Viewer selection")?);
    Ok(request)
}

impl Viewer {
    pub(crate) fn visible_raster(&self) -> Option<&Raster> {
        if let Some(session) = &self.lightbox {
            return Some(&session.selected().raster);
        }
        match self.document.as_ref()? {
            Document::Pdf(_) => self.pages.get(&self.page),
            Document::Image(..) => self.raster.as_ref(),
            Document::Media(_) => None,
        }
    }

    fn visual_source(&self) -> Result<QuoteRequest, String> {
        if let Some(session) = &self.lightbox {
            return session.request();
        }
        if let Some(Document::Media(media)) = &self.document {
            return media.request(self.path.as_deref());
        }
        let page = matches!(self.document, Some(Document::Pdf(_))).then_some(self.page as u32 + 1);
        quote::document("com.crowbaros.Viewer", self.path.as_deref(), None, page)
    }

    pub(crate) fn ask_agent(&mut self, _: &AskAgent, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.prompt.is_some() {
            return;
        }
        self.quote_visible(cx);
    }

    fn quote_offer(&self, cx: &gpui::App) -> Option<(QuoteOffer, Snapshot)> {
        if let Some(markup) = &self.markup {
            let source = markup.editor.document.picture.source.clone();
            let QuoteRequest::Submit { metadata, .. } = &markup.request;
            let (kind, label) = if metadata.timestamp_ms.is_some() {
                (QuoteOffer::Frame, "Video frame")
            } else {
                (QuoteOffer::VisibleImage, "Visible image")
            };
            return Some((kind, Box::new(move || quote::png(&source, label))));
        }
        if let Some(Document::Media(media)) = &self.document {
            let frame = media.frame()?;
            return Some((
                QuoteOffer::Frame,
                Box::new(move || quote::png(&frame.quote_pixels()?, "Video frame")),
            ));
        }
        if self.page_text_range().is_some() || self.panel_selection(cx).is_some() {
            return None;
        }
        let raster = self.visible_raster()?.clone();
        Some((
            QuoteOffer::VisibleImage,
            Box::new(move || quote::png(&raster.pixels()?, "Visible image")),
        ))
    }

    fn quote_visible(&mut self, cx: &mut Context<Self>) {
        let failed = |s: &mut Self, error| s.status = error;
        match (self.quote(cx), self.quote_offer(cx)) {
            (Ok(request), Some((kind, snapshot))) => quote::offer(request, kind, snapshot, cx, failed),
            (request, _) => quote::open(request, cx, failed),
        }
    }

    pub(crate) fn begin_markup(&mut self, lasso: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.prompt.is_some() || self.markup.is_some() {
            return;
        }
        let frame = if self.lightbox.is_none()
            && let Some(Document::Media(media)) = &self.document
        {
            let Some(frame) = media.frame() else {
                self.report("Audio has no video frame to mark up.", cx);
                cx.notify();
                return;
            };
            if let Err(error) = media.freeze() {
                self.report(error, cx);
                cx.notify();
                return;
            }
            Some(frame)
        } else {
            None
        };
        let raster = self.visible_raster().cloned();
        if raster.is_none() && frame.is_none() {
            self.status = "Wait for the picture or page to load.".into();
            cx.notify();
            return;
        };
        if let Some(playback) = &mut self.playback {
            playback.freeze();
        }
        let request = self.visual_source();
        self.busy = true;
        let task = cx.background_executor().spawn(async move {
            let raster = if let Some(frame) = frame {
                let pixels = frame.pixels()?;
                Raster::new(pixels.width(), pixels.height(), pixels.into_raw()).ok_or("Invalid video frame.")?
            } else {
                raster.ok_or("No visible image.")?
            };
            Markup::new(raster, request?, lasso)
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                match result {
                    Ok(markup) => {
                        s.markup = Some(markup);
                        s.status.clear();
                        s.focus.focus(w, cx);
                    }
                    Err(error) => s.status = error,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn redraw_markup(&mut self, cx: &mut Context<Self>) {
        let Some(markup) = &mut self.markup else { return };
        cx.notify();
        if markup.rendering {
            markup.dirty = true;
            return;
        }
        markup.rendering = true;
        markup.dirty = false;
        let picture = markup.editor.picture().clone();
        let session = markup.editor.document.picture.source.clone();
        let task = cx.background_executor().spawn(async move {
            let pixels = picture.render().ok()?;
            crowbar_ui::render_image_from_rgba(pixels.width(), pixels.height(), Arc::unwrap_or_clone(pixels).into_raw())
        });
        cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |s, cx| {
                let Some(m) = &mut s.markup else { return };
                if !Arc::ptr_eq(&m.editor.document.picture.source, &session) {
                    return;
                }
                m.rendering = false;
                if m.dirty {
                    s.redraw_markup(cx);
                    return;
                }
                if let Some(image) = image {
                    let old = std::mem::replace(&mut m.preview, image);
                    s.retire_markup_image(old);
                    s.status.clear();
                } else {
                    s.status = "Could not preview this edit. Undo and try again.".into();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retire_markup_image(&mut self, image: Arc<RenderImage>) {
        if !self.visible_raster().is_some_and(|r| Arc::ptr_eq(&r.image, &image)) {
            self.retired.push(image);
        }
    }

    fn close_markup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(markup) = self.markup.take() {
            self.retire_markup_image(markup.preview);
        }
        self.status.clear();
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn ask_markup(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.markup.as_ref() else { return };
        if self.busy || m.selecting || m.editor.dragging() || m.editor.label.is_some() {
            return;
        }
        let mut picture = m.editor.picture().clone();
        if let Some(crop) = m.selection() {
            picture.crop = crop;
        } else if m.lasso {
            self.status = "Drag across the image to select a region.".into();
            cx.notify();
            return;
        } else if !m.edited() {
            if let Some(session) = &self.lightbox {
                session.ask(cx);
            } else if matches!(self.document, Some(Document::Media(_))) {
                quote::offer(
                    m.request.clone(),
                    QuoteOffer::Frame,
                    move || quote::png(&picture.source, "Video frame"),
                    cx,
                    |s, error| s.status = error,
                );
            } else {
                self.quote_visible(cx);
            }
            return;
        }
        let request = m.request.clone();
        self.busy = true;
        let task = cx
            .background_executor()
            .spawn(async move { visual_quote(request, picture) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                quote::open(result, cx, |s, error| s.status = error);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn create_theme(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(Document::Image(picture, opened))) = (self.path.clone(), &self.document) else {
            return;
        };
        if self.busy || self.prompt.is_some() {
            return;
        }
        if self.view.quarter_turns != 0
            || self.playback.is_some()
            || opened.is_none()
            || !handoff::accepts_original(&path, picture)
        {
            self.save_picture(true, w, cx);
            return;
        }
        let opened = *opened;
        self.busy = true;
        self.status = "Opening Theme Studio…".into();
        let task = cx
            .background_executor()
            .spawn(async move { handoff::open_in_theme_studio(&path, opened) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(()) => {
                        eprintln!("VIEWER theme-studio=opened");
                        s.report("Opened picture in Theme Studio.", cx);
                    }
                    Err(error) => s.report(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn save_copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.save_picture(false, w, cx);
    }

    pub(crate) fn save_picture(&mut self, theme: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.prompt.is_some() {
            return;
        }
        let Some(path) = self
            .lightbox
            .as_ref()
            .map(|session| session.selected().path.as_path())
            .or(self.path.as_deref())
            .or_else(|| {
                let QuoteRequest::Submit { metadata, .. } = &self.markup.as_ref()?.request;
                metadata.file_path.as_deref().map(Path::new)
            })
        else {
            return;
        };
        let Some(dir) = path.parent() else { return };
        let raster = self.visible_raster().cloned();
        let frame = match &self.document {
            Some(Document::Media(media)) if self.lightbox.is_none() => media.frame(),
            _ => None,
        };
        if self
            .markup
            .as_ref()
            .is_some_and(|m| m.selecting || m.editor.dragging() || m.editor.label.is_some())
        {
            return;
        }
        let picture = self.markup.as_ref().map(|m| {
            let mut picture = m.editor.picture().clone();
            if let Some(crop) = m.selection() {
                picture.crop = crop;
            }
            picture
        });
        if picture.is_none() && raster.is_none() && frame.is_none() {
            return;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Picture");
        let name = if frame.is_some() {
            format!("{stem}-frame.png")
        } else {
            format!("{stem}-edited.png")
        };
        let picker = cx.prompt_for_new_path(dir, Some(&name));
        self.busy = true;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move {
                            let pixels = match picture {
                                Some(picture) => picture.render().map_err(|e| e.to_string())?,
                                None => Arc::new(if let Some(frame) = frame {
                                    frame.pixels()?
                                } else {
                                    raster.ok_or("No picture.")?.pixels()?
                                }),
                            };
                            let saved = save_copy(&path, &pixels)?;
                            if theme {
                                handoff::open_saved_picture(&saved)
                                    .map_err(|error| format!("Copy saved. Could not open Theme Studio. {error}"))?;
                            }
                            Ok(Some(path))
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err("Could not choose a destination.".to_owned()),
            };
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.focus.focus(w, cx);
                match result {
                    Ok(Some(path)) => {
                        s.close_markup(w, cx);
                        if theme {
                            eprintln!("VIEWER theme-studio=opened");
                            s.report("Saved a copy and opened it in Theme Studio.", cx);
                        } else {
                            s.report(format!("Saved a copy to {}", path.display()), cx);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => s.report(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
