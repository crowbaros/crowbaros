// SPDX-License-Identifier: MIT
//! The picture shown full size over the drawer, and those it steps through.

use std::{rc::Rc, sync::Arc};

use crowbar_protocol::lever::ViewedImageWire;
use gpui::{App, FocusHandle, RenderImage, SharedString, Task, Window};

use crate::agent::{ImageAttachmentWire, StagedImage, types::ImageLaunch};

/// Where one picture of the full-size view comes from.
#[derive(Clone)]
pub(crate) enum LightboxSource {
    Staged(StagedImage),
    Attachment {
        thread: String,
        attachment: ImageAttachmentWire,
    },
    /// A picture the Agent looked at.
    Viewed {
        thread: String,
        image: Arc<ViewedImageWire>,
    },
}

impl LightboxSource {
    pub(crate) fn title(&self) -> String {
        match self {
            Self::Staged(image) => image.label.clone(),
            Self::Attachment { attachment, .. } => attachment.label.clone(),
            Self::Viewed { image, .. } => image.name.clone(),
        }
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Image".to_owned())
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        match self {
            Self::Staged(image) => (image.width, image.height),
            Self::Attachment { attachment, .. } => (attachment.width, attachment.height),
            Self::Viewed { image, .. } => (image.width, image.height),
        }
    }

    pub(crate) fn is_attachment(&self, id: &str) -> bool {
        matches!(self, Self::Attachment { attachment, .. } if attachment.id == id)
    }

    pub(crate) fn is_viewed(&self, thread: &str, id: &str) -> bool {
        matches!(self, Self::Viewed { thread: of, image } if of == thread && image.id == id)
    }
}

/// Computes the next clamped lightbox index when stepping by `delta` (`-1` or `+1`).
pub(crate) fn step_lightbox_index(index: usize, len: usize, delta: isize) -> usize {
    index.saturating_add_signed(delta).min(len.saturating_sub(1))
}

pub(crate) const PICTURE_REMOVED: &str = "The larger picture is no longer kept.";

/// How the larger picture stands. The thumbnail shows until it is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LargerPicture {
    Loading,
    Shown,
    /// Lever keeps the thumbnail alone.
    Removed,
    Failed(SharedString),
}

/// The places the keyboard can be in the full-size view.
#[derive(Clone)]
pub(crate) struct LightboxFocus {
    pub(crate) view: FocusHandle,
    pub(crate) viewer: FocusHandle,
    pub(crate) previous: FocusHandle,
    pub(crate) next: FocusHandle,
    pub(crate) quote: FocusHandle,
    pub(crate) close: FocusHandle,
    pub(crate) retry: FocusHandle,
}

/// The open full-size view.
pub(crate) struct LightboxState {
    pub(crate) items: Rc<[LightboxSource]>,
    pub(crate) index: usize,
    pub(crate) larger: LargerPicture,
    /// The larger picture's PNG in base64, once it has come.
    pub(crate) data_base64: Option<Arc<str>>,
    pub(crate) image: Option<Arc<RenderImage>>,
    /// The larger picture as a message holds it, or why none can.
    pub(crate) sendable: Option<Result<StagedImage, SharedString>>,
    /// Why the last press of Quote changed nothing.
    pub(crate) notice: Option<SharedString>,
    pub(crate) decoding: Option<Task<()>>,
    /// The picture's own file can open in Viewer.
    pub(crate) original: bool,
    pub(crate) launch: ImageLaunch,
    pub(crate) focus: LightboxFocus,
    /// The thumbnail that opened the view.
    pub(crate) opener: Option<FocusHandle>,
}

impl LightboxState {
    pub(crate) fn new(items: Vec<LightboxSource>, index: usize, opener: Option<FocusHandle>, cx: &App) -> Self {
        let stop = || cx.focus_handle().tab_stop(true);
        Self {
            index: index.min(items.len().saturating_sub(1)),
            items: items.into(),
            larger: LargerPicture::Loading,
            data_base64: None,
            image: None,
            sendable: None,
            notice: None,
            decoding: None,
            original: false,
            launch: ImageLaunch::Ready,
            focus: LightboxFocus {
                view: cx.focus_handle(),
                viewer: stop(),
                previous: stop(),
                next: stop(),
                quote: stop(),
                close: stop(),
                retry: stop(),
            },
            opener,
        }
    }

    pub(crate) fn item(&self) -> Option<&LightboxSource> {
        self.items.get(self.index)
    }

    pub(crate) fn has_previous(&self) -> bool {
        self.index > 0
    }

    pub(crate) fn has_next(&self) -> bool {
        self.index + 1 < self.items.len()
    }

    pub(crate) fn can_retry(&self) -> bool {
        matches!(self.larger, LargerPicture::Failed(_)) && !matches!(self.item(), Some(LightboxSource::Staged(_)))
    }

    /// Whether the picture in view has a Quote button. One that waits in the
    /// message box is there already.
    pub(crate) fn offers_quote(&self) -> bool {
        matches!(
            self.item(),
            Some(LightboxSource::Attachment { .. } | LightboxSource::Viewed { .. })
        )
    }

    /// Why the picture in view cannot be quoted now.
    pub(crate) fn quote_refusal(&self) -> Option<SharedString> {
        match (&self.larger, &self.sendable) {
            (LargerPicture::Shown, Some(Ok(_))) => None,
            (LargerPicture::Shown, Some(Err(reason))) | (LargerPicture::Failed(reason), _) => Some(reason.clone()),
            (LargerPicture::Removed, _) => Some(PICTURE_REMOVED.into()),
            (LargerPicture::Loading, _) | (LargerPicture::Shown, None) => Some("Wait for the picture to load.".into()),
        }
    }

    /// The controls the keyboard reaches, in the order they are drawn. Quote
    /// stays among them while it is off, so that its reason can be read.
    fn stops(&self) -> Vec<&FocusHandle> {
        [
            (self.original, &self.focus.viewer),
            (self.has_previous(), &self.focus.previous),
            (self.has_next(), &self.focus.next),
            (self.offers_quote(), &self.focus.quote),
            (true, &self.focus.close),
            (self.can_retry(), &self.focus.retry),
        ]
        .into_iter()
        .filter_map(|(there, handle)| there.then_some(handle))
        .collect()
    }

    /// Where Tab or Shift+Tab goes, around the ends of the view.
    pub(crate) fn step_focus(&self, forward: bool, window: &Window) -> Option<FocusHandle> {
        let stops = self.stops();
        let at = stops.iter().position(|handle| handle.is_focused(window));
        let next = match at {
            Some(at) if forward => (at + 1) % stops.len(),
            Some(at) => (at + stops.len() - 1) % stops.len(),
            None if forward => 0,
            None => stops.len() - 1,
        };
        stops.get(next).copied().cloned()
    }

    pub(crate) fn holds_focus(&self, window: &Window) -> bool {
        let focus = &self.focus;
        [
            &focus.view,
            &focus.viewer,
            &focus.previous,
            &focus.next,
            &focus.quote,
            &focus.close,
            &focus.retry,
        ]
        .iter()
        .any(|handle| handle.is_focused(window))
    }

    /// Where the keyboard goes when its control can no longer be pressed:
    /// the other arrow, or the view itself.
    pub(crate) fn settle_focus(&self, window: &Window) -> Option<FocusHandle> {
        if !self.holds_focus(window)
            || self.focus.view.is_focused(window)
            || self.stops().iter().any(|handle| handle.is_focused(window))
        {
            return None;
        }
        let other = if self.focus.previous.is_focused(window) && self.has_next() {
            &self.focus.next
        } else if self.focus.next.is_focused(window) && self.has_previous() {
            &self.focus.previous
        } else {
            &self.focus.view
        };
        Some(other.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::step_lightbox_index;

    #[test]
    fn stepping_stays_within_the_row_and_moves_by_one_inside_it() {
        for len in 0..6usize {
            for index in 0..len.max(1) {
                let back = step_lightbox_index(index, len, -1);
                let on = step_lightbox_index(index, len, 1);
                assert_eq!(back, index.saturating_sub(1));
                assert_eq!(on, if index + 1 < len { index + 1 } else { index });
            }
        }
    }
}
