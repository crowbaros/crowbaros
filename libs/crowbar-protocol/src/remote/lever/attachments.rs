// SPDX-License-Identifier: MIT

use super::{Queued, Row, Turn};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadKind {
    /// A PNG that Lever shows to the Model.
    Image,
    /// Any other file, kept as it is.
    Document,
}

/// A quoted passage and what the person says about it, both Markdown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub text: String,
    pub comment: String,
}

/// A file the person sent with a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Attachment {
    /// `image` is an ID for `read_image`.
    Image {
        image: String,
        name: Option<String>,
        width: u32,
        height: u32,
    },
    Document {
        name: String,
        mime_type: String,
        bytes: u32,
    },
}

impl Turn {
    pub(super) fn drop_attachments(&mut self) {
        self.attachments.clear();
        for Queued { attachments, .. } in &mut self.queued {
            attachments.clear();
        }
        for row in &mut self.rows {
            if let Row::Steer { attachments, .. } = row {
                attachments.clear();
            }
        }
    }
}
