// SPDX-License-Identifier: MIT
use super::{Raster, Viewer};
use crate::{animation::Job, large_image::Original, vips::REGION_PIXELS};
use crowbar_markup::PixelRect;
use gpui::{AnyElement, Bounds, Context, ImageId, Pixels, RenderImage, canvas, img, point, prelude::*, px, size};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request {
    rect: PixelRect,
    output: (u32, u32),
}

impl Request {
    fn visible(
        native: (u32, u32),
        preview: (u32, u32),
        bounds: Bounds<Pixels>,
        clip: Bounds<Pixels>,
        scale: f32,
        budget: u64,
        ready: Option<Self>,
    ) -> Option<Self> {
        let visible = bounds.intersect(&clip);
        if visible.size.width <= px(0.)
            || visible.size.height <= px(0.)
            || (f32::from(bounds.size.width) * scale <= preview.0 as f32
                && f32::from(bounds.size.height) * scale <= preview.1 as f32)
        {
            return None;
        }
        if let Some(loaded) = ready
            && loaded.output == (loaded.rect.width, loaded.rect.height)
            && u64::from(loaded.output.0) * u64::from(loaded.output.1) <= budget
            && loaded.placement(bounds, native).intersect(&visible) == visible
        {
            return Some(loaded);
        }
        let axis = |start: Pixels, end: Pixels, extent: Pixels, length: u32| {
            let ratio = f64::from(length) / f64::from(f32::from(extent));
            let first = (f64::from(f32::from(start)) * ratio).floor() as u32;
            let last = (f64::from(f32::from(end)) * ratio).ceil() as u32;
            let margin = (96. * ratio).ceil() as u32;
            let min = first.saturating_sub(margin);
            let max = last.saturating_add(margin).min(length);
            (min, max.saturating_sub(min))
        };
        let (x, width) = axis(
            visible.left() - bounds.left(),
            visible.right() - bounds.left(),
            bounds.size.width,
            native.0,
        );
        let (y, height) = axis(
            visible.top() - bounds.top(),
            visible.bottom() - bounds.top(),
            bounds.size.height,
            native.1,
        );
        let rect = PixelRect { x, y, width, height };
        if !rect.fits_inside(native.0, native.1) {
            return None;
        }
        let pixels = u64::from(width) * u64::from(height);
        let max_scale = (budget as f64 / pixels as f64)
            .sqrt()
            .min(1.)
            .min(8192. / f64::from(width.max(height)));
        let ratio = if max_scale < 1. {
            let display = f64::from(f32::from(bounds.size.width) * scale) / f64::from(native.0);
            max_scale.min(display)
        } else {
            1.
        };
        let scaled = |side| (f64::from(side) * ratio).floor().max(1.) as u32;
        Some(Self {
            rect,
            output: (scaled(width), scaled(height)),
        })
    }

    fn placement(self, bounds: Bounds<Pixels>, native: (u32, u32)) -> Bounds<Pixels> {
        let x = bounds.size.width / native.0 as f32;
        let y = bounds.size.height / native.1 as f32;
        Bounds::new(
            bounds.origin + point(x * self.rect.x as f32, y * self.rect.y as f32),
            size(x * self.rect.width as f32, y * self.rect.height as f32),
        )
    }
}

struct Entry {
    request: Request,
    job: Job,
    image: Option<Arc<RenderImage>>,
}

#[derive(Default)]
pub(crate) struct Details(BTreeMap<ImageId, Entry>);

impl Viewer {
    pub(crate) fn retain_details(&mut self) {
        let visible = self.lightbox.as_ref().map(crate::lightbox::Lightbox::visible_images);
        let current = self.raster.as_ref().map(|r| r.image.id);
        self.details.0.retain(|id, entry| {
            let keep = self.markup.is_none()
                && !self.grid.visible
                && visible.as_ref().map_or(Some(*id) == current, |ids| ids.contains(id));
            if !keep && let Some(image) = entry.image.take() {
                self.retired.push(image);
            }
            keep
        });
    }

    pub(crate) fn picture_pixels(&self, raster: &Raster, cx: &Context<Self>) -> AnyElement {
        let overview = raster.image.clone();
        let Some(source) = raster.original.clone() else {
            return img(overview).size_full().into_any_element();
        };
        let existing = self.details.0.get(&overview.id).map(|e| (e.request, e.image.clone()));
        let count = self.lightbox.as_ref().map_or(1, |s| s.visible_images().len()).max(1) as u64;
        let preview = (raster.width, raster.height);
        let native = source.dimensions();
        let view = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |bounds, (), w, cx| {
                let clip = w.content_mask().bounds;
                let ready = existing
                    .as_ref()
                    .and_then(|(shown, image)| image.as_ref().map(|_| *shown));
                let request = Request::visible(
                    native,
                    preview,
                    bounds,
                    clip,
                    w.scale_factor(),
                    REGION_PIXELS / count,
                    ready,
                );
                let key = overview.id;
                let (image, pixels) = if let Some((shown, Some(image))) = existing.as_ref()
                    && Some(*shown) == request
                {
                    (image.clone(), shown.placement(bounds, native))
                } else {
                    (overview, bounds)
                };
                let _ = w.paint_image(bounds, pixels, px(0.).into(), image, 0, false);
                if existing.map(|(shown, _)| shown) != request {
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |v, cx| v.request_detail(key, source, request, cx));
                    });
                }
            },
        )
        .size_full()
        .into_any_element()
    }

    fn request_detail(&mut self, key: ImageId, source: Original, request: Option<Request>, cx: &mut Context<Self>) {
        if let Some(entry) = self.details.0.remove(&key)
            && let Some(image) = entry.image
        {
            self.retire_image(image);
        }
        let Some(request) = request else { return };
        let job = Job::default();
        let cancelled = job.token();
        self.details.0.insert(
            key,
            Entry {
                request,
                job,
                image: None,
            },
        );
        let timer = cx.background_executor().timer(Duration::from_millis(60));
        cx.spawn(async move |this, cx| {
            timer.await;
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let signal = cancelled.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rgba = source.region(request.rect, request.output, &signal)?;
                    crowbar_ui::render_image_from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
                        .ok_or_else(|| "Could not display this area.".to_string())
                })
                .await;
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update(cx, |s, cx| {
                let Some(entry) = s.details.0.get_mut(&key) else { return };
                if !Arc::ptr_eq(&entry.job.token(), &cancelled) {
                    return;
                }
                match result {
                    Ok(image) => entry.image = Some(image),
                    Err(error) => s.report(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pan(offset: i32, budget: u64, ready: Option<Request>) -> Request {
        Request::visible(
            (10000, 10000),
            (2048, 2048),
            Bounds::new(
                point(px(-4500. + offset as f32), px(-4600.)),
                size(px(10000.), px(10000.)),
            ),
            Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(800.))),
            1.,
            budget,
            ready,
        )
        .unwrap()
    }

    #[test]
    fn panning_uses_loaded_native_pixels_only_inside_the_available_margin() {
        let first = pan(0, REGION_PIXELS, None);
        for offset in -200_i32..=200 {
            let moved = pan(offset, REGION_PIXELS, Some(first));
            assert_eq!(moved == first, offset.abs() <= 96);
            assert!(moved.rect.x as i32 <= 4500 - offset);
            assert!((moved.rect.x + moved.rect.width) as i32 >= 5500 - offset);
        }
    }

    #[test]
    fn a_smaller_share_of_the_cache_releases_the_old_tile_and_zoom_replaces_subsampled_pixels() {
        let full = pan(0, REGION_PIXELS, None);
        let smaller = pan(10, REGION_PIXELS / 12, Some(full));
        assert_ne!(smaller, full);
        assert!(u64::from(smaller.output.0) * u64::from(smaller.output.1) <= REGION_PIXELS / 12);
        assert_eq!(pan(0, REGION_PIXELS, Some(smaller)), full);
    }
}
