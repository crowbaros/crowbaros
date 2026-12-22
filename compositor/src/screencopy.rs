//! Version 1 of wlr-screencopy on the shell and ordinary app sockets.

use std::borrow::Cow;

use fulcrum_wire::protocol::{
    wayland::wl_display,
    wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager},
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::Rect,
    image::format,
    limits::{CLIENT_PIXEL_BYTES, CLIENT_SCREENCOPY_FRAMES},
    model::{
        ids::ClientId,
        output::Output,
        scene::{Audience, Element},
        screencopy::Frame,
    },
    scene::scale_rect,
};

fn capture_rect(output: &Output, region: Option<Rect>) -> Option<Rect> {
    let bounds = Rect::new(0, 0, output.size.0, output.size.1);
    let pixels = if let Some(region) = region {
        let (w, h) = output.logical_size();
        let clipped = region.intersection(&Rect::new(0, 0, w, h));
        if clipped.is_empty() {
            return None;
        }
        let mut rect = scale_rect(clipped, output.scale_120);
        // A rounded logical extent still includes the output's final physical pixel.
        if clipped.x + clipped.width == w {
            rect.width = bounds.width - rect.x;
        }
        if clipped.y + clipped.height == h {
            rect.height = bounds.height - rect.y;
        }
        rect.intersection(&bounds)
    } else {
        bounds
    };
    (!pixels.is_empty()
        && pixels.width.checked_mul(4).is_some()
        && i64::from(pixels.width) * i64::from(pixels.height) <= (CLIENT_PIXEL_BYTES / 4) as i64)
        .then_some(pixels)
}

impl State {
    pub(crate) fn screencopy_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: manager::Request,
    ) -> Result<(), ProtocolError> {
        let (new_id, output, cursor, region) = match request {
            manager::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, output, overlay_cursor, None),
            manager::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (frame, output, overlay_cursor, Some(Rect::new(x, y, width, height))),
            manager::Request::Destroy => return Ok(()),
        };
        let client = self.connected_client(client_id);
        let Some(ObjectKind::Output(number)) = client.objects.get(&output.0).map(|o| &o.kind) else {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: "screencopy requires a wl_output".into(),
            });
        };
        if client
            .objects
            .values()
            .filter(|obj| matches!(obj.kind, ObjectKind::ScreencopyFrame(_)))
            .count()
            >= CLIENT_SCREENCOPY_FRAMES
        {
            return Err(ProtocolError {
                object,
                code: wl_display::error::NO_MEMORY,
                message: "too many outstanding screencopy frames".into(),
            });
        }
        let offer = self
            .outputs()
            .iter()
            .find(|o| o.number == *number && !self.locked())
            .and_then(|output| {
                Some(Frame {
                    output: output.number,
                    output_size: output.size,
                    scale: output.scale_120,
                    pixels: capture_rect(output, region)?,
                    cursor: cursor != 0,
                })
            });
        let client = self.dispatching_client(client_id);
        client.create(
            new_id,
            Cow::Borrowed(frame::NAME),
            Some(&frame::INFO),
            1,
            ObjectKind::ScreencopyFrame(offer),
        )?;
        if let Some(Frame { pixels, .. }) = offer {
            client.send(
                new_id.0,
                frame::Event::Buffer {
                    format: format::ARGB8888,
                    width: pixels.width as u32,
                    height: pixels.height as u32,
                    stride: pixels.width as u32 * 4,
                },
            );
        } else {
            client.send(new_id.0, frame::Event::Failed);
        }
        Ok(())
    }

    pub(crate) fn screencopy_frame_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        offer: Option<Frame>,
        request: frame::Request,
    ) -> Result<(), ProtocolError> {
        let buffer = match request {
            frame::Request::Destroy => return Ok(()),
            frame::Request::Copy { buffer } => buffer,
            frame::Request::CopyWithDamage { .. } => {
                return Err(ProtocolError {
                    object,
                    code: wl_display::error::INVALID_METHOD,
                    message: "damage requires screencopy version 2".into(),
                });
            }
        };
        let offer = offer.ok_or_else(|| ProtocolError {
            object,
            code: frame::error::ALREADY_USED,
            message: "screencopy frame is finished".into(),
        })?;
        let client = self.dispatching_client(client_id);
        if let Some(entry) = client.objects.get_mut(&object) {
            entry.kind = ObjectKind::ScreencopyFrame(None);
        }
        let buffer_id = match client.objects.get(&buffer.0).map(|o| &o.kind) {
            Some(ObjectKind::Buffer(id)) => *id,
            _ => {
                return Err(ProtocolError {
                    object,
                    code: frame::error::INVALID_BUFFER,
                    message: "expected a wl_buffer".into(),
                });
            }
        };
        let rect = offer.pixels;
        if !self.matches_screencopy_buffer(buffer_id, (rect.width, rect.height)) {
            return Err(ProtocolError {
                object,
                code: frame::error::INVALID_BUFFER,
                message: "buffer does not match screencopy offer".into(),
            });
        }
        let received = self
            .screencopy_image(client_id, offer)
            .is_some_and(|image| self.write_capture_buffer(buffer_id, &image).is_ok());
        let client = self.dispatching_client(client_id);
        if received {
            let (tv_sec_hi, tv_sec_lo, tv_nsec) = crate::capture::monotonic_timestamp();
            client.send(object, frame::Event::Flags { flags: 0 });
            client.send(
                object,
                frame::Event::Ready {
                    tv_sec_hi,
                    tv_sec_lo,
                    tv_nsec,
                },
            );
        } else {
            client.send(object, frame::Event::Failed);
        }
        Ok(())
    }

    fn screencopy_image(&mut self, client: ClientId, offer: Frame) -> Option<crate::image::Image> {
        if self.locked()
            || self.showing_idle_art()
            || !self
                .outputs()
                .iter()
                .any(|o| o.number == offer.output && o.size == offer.output_size && o.scale_120 == offer.scale)
        {
            return None;
        }
        let audience = if self.client(client)?.identity.is_shell() {
            Audience::Person
        } else {
            Audience::App
        };
        let mut scene = self.screencopy_scene(offer.output, offer.cursor, audience)?;
        // Asks are trusted compositor surfaces and are excluded from every capture.
        scene
            .elements
            .retain(|element| !matches!(element, Element::Scrim { .. } | Element::Ask { .. }));
        let crop = offer.pixels;
        scene.size = (crop.width, crop.height);
        for element in &mut scene.elements {
            if let Element::Surface { clip: Some(clip), .. } = element {
                *clip = clip.translated(-crop.x, -crop.y);
            }
            let (Element::Solid { rect, .. }
            | Element::Frame { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Surface { rect, .. }
            | Element::Ask { rect, .. }
            | Element::Cursor { rect, .. }
            | Element::Icon { rect, .. }
            | Element::Glyph { rect, .. }
            | Element::AgentPointer { rect, .. }) = element;
            *rect = rect.translated(-crop.x, -crop.y);
        }
        self.render_capture(&scene).ok()
    }
}
