// SPDX-License-Identifier: MIT
use super::Document;
use crate::quote_intake::PreparedQuote;
use crowbar_protocol::quote::{QuoteMetadata, QuoteRegion, QuoteRequest};

pub(super) fn prepare(document: Document, origin: (u32, u32)) -> Option<PreparedQuote> {
    let crop = document.picture.crop;
    let region = QuoteRegion {
        x: origin.0.checked_add(crop.x)?,
        y: origin.1.checked_add(crop.y)?,
        width: crop.width,
        height: crop.height,
    };
    let pixels = document.picture.render().ok()?;
    let image = crowbar_ui::quote::png(&pixels, "Screenshot").ok()?;
    PreparedQuote::local(QuoteRequest::Submit {
        text: None,
        images: vec![image],
        metadata: QuoteMetadata {
            app: Some("Screenshot".into()),
            region: Some(region),
            ..Default::default()
        },
    })
    .ok()
}
