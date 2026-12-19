// SPDX-License-Identifier: MIT
use super::{GlobalQuotePopover, PendingImage, StagedImage};
use crate::quote_intake::{OfferedImage, PreparedQuoteImage};
use crowbar_protocol::quote::QuoteOffer;
use gpui::{Context, Window};

impl PendingImage {
    pub(super) fn prepared(id: u64, image: PreparedQuoteImage) -> Self {
        Self {
            staged: StagedImage {
                id,
                mime_type: "image/png".into(),
                width: image.width,
                height: image.height,
                label: image.label,
                data_base64: image.png_base64.into(),
                source_path: None,
            },
            render: image.thumbnail,
        }
    }
}

pub(super) enum Snapshot {
    Available {
        image: OfferedImage,
        _expiry: gpui::Task<()>,
    },
    Loading,
    Attached(QuoteOffer),
    Removed(QuoteOffer, PendingImage),
}

impl Snapshot {
    pub(super) fn available(image: OfferedImage, cx: &mut Context<GlobalQuotePopover>) -> Self {
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crowbar_protocol::quote::OFFER_TIMEOUT)
                .await;
            let _ = this.update(cx, |this, cx| {
                if matches!(this.snapshot, Some(Self::Available { .. })) {
                    this.snapshot = None;
                    this.notice = Some("The preview expired. Ask again to attach it.");
                    cx.notify();
                }
            });
        });
        Self::Available { image, _expiry: expiry }
    }

    pub(super) fn label(&self) -> &'static str {
        let kind = match self {
            Self::Available { image, .. } => image.kind,
            Self::Removed(kind, _) => *kind,
            Self::Loading => return "Preparing preview…",
            Self::Attached(QuoteOffer::Frame) => return "Remove frame",
            Self::Attached(QuoteOffer::VisibleImage) => return "Remove visible image",
        };
        match kind {
            QuoteOffer::VisibleImage => "Attach visible image",
            QuoteOffer::Frame => "Attach visible frame",
        }
    }
}

impl GlobalQuotePopover {
    pub(super) fn remove_image(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(pos) = self.images.iter().position(|img| img.staged.id == id) {
            let removed = self.images.remove(pos);
            if let Some(Snapshot::Attached(kind)) = self.snapshot {
                self.snapshot = Some(Snapshot::Removed(kind, removed));
            } else {
                cx.drop_image(removed.render, Some(w));
            }
            self.notice = None;
            cx.notify();
        }
    }

    pub(super) fn preparing_image(&self) -> bool {
        matches!(self.snapshot, Some(Snapshot::Loading))
    }

    pub(super) fn toggle_snapshot(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() || self.preparing_image() || self.model.read(cx).snapshot.locked {
            return;
        }
        self.notice = None;
        match self.snapshot.take() {
            Some(Snapshot::Available { image: offer, .. }) => {
                let kind = offer.kind;
                self.snapshot = Some(Snapshot::Loading);
                let work = cx.background_executor().spawn(async move { offer.request() });
                cx.spawn(async move |this, cx| {
                    let result = work.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(image) = result {
                            this.images.push(PendingImage::prepared(1, image));
                            this.snapshot = Some(Snapshot::Attached(kind));
                        } else {
                            this.snapshot = None;
                            this.notice = Some("The preview is unavailable. Ask again from the source to attach it.");
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Some(Snapshot::Attached(kind)) => {
                self.snapshot = Some(Snapshot::Attached(kind));
                self.remove_image(1, w, cx);
            }
            Some(Snapshot::Removed(kind, image)) => {
                self.images.push(image);
                self.snapshot = Some(Snapshot::Attached(kind));
            }
            Some(Snapshot::Loading) | None => return,
        }
        cx.notify();
    }
}
