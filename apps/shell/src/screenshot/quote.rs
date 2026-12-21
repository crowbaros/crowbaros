// SPDX-License-Identifier: MIT
use super::Document;
use crate::quote_intake::PreparedQuote;
use crowbar_protocol::quote::{QuoteMetadata, QuoteRegion, QuoteRequest};

pub(super) fn prepare(document: Document, origin: (u32, u32)) -> Option<PreparedQuote> {
    let pixels = document.picture.render().ok()?;
    prepare_pixels(&document, origin, &pixels)
}

pub(super) fn prepare_pixels(
    document: &Document,
    origin: (u32, u32),
    pixels: &image::RgbaImage,
) -> Option<PreparedQuote> {
    let region = match document.picture.source_bounds() {
        Some(bounds) => Some(QuoteRegion {
            x: origin.0.checked_add(bounds.x)?,
            y: origin.1.checked_add(bounds.y)?,
            width: bounds.width,
            height: bounds.height,
        }),
        None => None,
    };
    let image = crowbar_ui::quote::png(pixels, "Screenshot").ok()?;
    PreparedQuote::local(QuoteRequest::Submit {
        destination: None,
        text: None,
        images: vec![image],
        metadata: QuoteMetadata {
            app: Some("Screenshot".into()),
            region,
            ..Default::default()
        },
    })
    .ok()
}
