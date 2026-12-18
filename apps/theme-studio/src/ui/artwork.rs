// SPDX-License-Identifier: MIT
use super::{Draft, Studio, StudioControl};
use gpui::{Context, Focusable, RenderImage, Window};
use std::sync::Arc;

pub(super) struct Artwork {
    pub(super) draft: Draft,
    previews: Vec<Arc<RenderImage>>,
}

impl Artwork {
    pub(super) fn blank() -> Self {
        Self {
            draft: Draft::blank(),
            previews: vec![],
        }
    }

    pub(super) fn prepare(draft: Draft) -> Result<Self, String> {
        let previews: Option<Vec<_>> = draft
            .pictures()
            .iter()
            .map(|item| {
                let picture = item.preview();
                crowbar_ui::render_image_from_rgba(picture.width, picture.height, picture.rgba.clone())
            })
            .collect();
        Ok(Self {
            draft,
            previews: previews.ok_or("Could not show this picture.")?,
        })
    }
}

impl Studio {
    pub(super) fn edit_draft(&mut self) {
        self.draft.changed();
        if !self.busy {
            self.message.clear();
            self.error = false;
        }
    }

    pub(super) fn focus_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.library.open = false;
        self.browsing = false;
        if self.design.is_some() {
            self.name.read(cx).focus_handle(cx).focus(w, cx);
        } else {
            self.controls.handle(StudioControl::Extract, cx).focus(w, cx);
        }
    }

    pub(super) fn set_design(&mut self, artwork: Artwork, changed: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.colors.reset();
        self.saved_preview = None;
        self.show_artwork(artwork, changed, w, cx);
    }

    pub(super) fn show_artwork(&mut self, artwork: Artwork, changed: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Artwork { draft, previews } = artwork;
        for preview in std::mem::replace(&mut self.previews, previews) {
            let _ = w.drop_image(preview);
        }
        self.controls
            .retain(|key| !matches!(key, StudioControl::Accent(_) | StudioControl::Wallpaper(_)));
        self.error = false;
        self.message.clear();
        if changed {
            self.edit_draft();
        } else {
            self.draft = Default::default();
        }
        if let Some(i) = draft.selected() {
            self.artwork_scroll.scroll_to_item(i);
        }
        self.editor_scroll.set_offset(Default::default());
        self.show_draft(draft, w, cx);
        cx.notify();
    }

    pub(super) fn show_draft(&mut self, draft: Draft, w: &mut Window, cx: &mut Context<Self>) {
        let name = draft.name.clone();
        if !self.draft.is_dirty() {
            self.saved_preview = Some(super::LiveEdit::design(&draft, None));
        }
        self.design = Some(draft);
        if self.name.read(cx).value().as_str() != name {
            self.name.update(cx, |field, cx| field.set_value(name, w, cx));
        }
        self.focus_editor(w, cx);
        self.update_title(w);
    }

    pub(super) fn update_title(&self, w: &mut Window) {
        let name = self
            .design
            .as_ref()
            .map(|d| d.name.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled");
        w.set_window_title(&format!("{name} — Theme Studio"));
    }

    pub(super) fn remove_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.design else { return };
        let Some(index) = draft.selected() else { return };
        if draft.remove(index).is_err() {
            return;
        }
        let _ = w.drop_image(self.previews.remove(index));
        if let Some(next) = draft.selected() {
            self.artwork_scroll.scroll_to_item(next);
            self.controls.handle(StudioControl::Wallpaper(next), cx).focus(w, cx);
        } else {
            self.controls.handle(StudioControl::Extract, cx).focus(w, cx);
        }
        self.edit_draft();
        self.message = "Wallpaper removed. The palette stays the same.".into();
    }
}
