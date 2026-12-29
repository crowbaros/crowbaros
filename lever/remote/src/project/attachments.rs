// SPDX-License-Identifier: MIT

use super::{images, local};
use crowbar_protocol::remote::lever::Attachment;

pub(super) fn attachments(
    turn: u64,
    images: &[local::ImageAttachmentWire],
    documents: &[local::DocumentAttachmentWire],
) -> Vec<Attachment> {
    let images = images
        .iter()
        .filter(|image| images::valid_id(&image.id))
        .map(|image| Attachment::Image {
            image: images::sent_id(turn, &image.id),
            name: image.label.clone(),
            width: image.width,
            height: image.height,
        });
    let documents = documents.iter().map(|document| Attachment::Document {
        name: document.name.clone(),
        mime_type: document.mime_type.clone(),
        bytes: u32::try_from(document.size).unwrap_or(u32::MAX),
    });
    images.chain(documents).collect()
}
