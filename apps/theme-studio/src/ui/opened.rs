// SPDX-License-Identifier: MIT
use super::{LiveEdit, Studio, StudioControl, WorkingTheme};
use crowbar_actions::{
    ActionError,
    appearance::library::{ImportReport, Imported},
};
use gpui::{Context, Focusable, RenderImage, Window};
use std::sync::Arc;

pub(super) struct Opened {
    pub(super) theme: WorkingTheme,
    pub(super) report: Option<ImportReport>,
    previews: Vec<Arc<RenderImage>>,
}

impl Opened {
    pub(super) fn blank() -> Self {
        Self {
            theme: WorkingTheme::blank(),
            report: None,
            previews: vec![],
        }
    }

    pub(super) fn prepare(theme: WorkingTheme) -> Result<Self, ActionError> {
        let previews: Option<Vec<_>> = theme
            .pictures()
            .iter()
            .map(|item| {
                let picture = item.preview();
                crowbar_ui::render_image_from_rgba(picture.width, picture.height, picture.rgba.clone())
            })
            .collect();
        Ok(Self {
            theme,
            report: None,
            previews: previews.ok_or_else(|| ActionError::internal("Could not show this picture."))?,
        })
    }

    pub(super) fn imported(imported: Imported) -> Result<Self, ActionError> {
        Ok(Self {
            report: Some(imported.report),
            ..Self::prepare(imported.theme)?
        })
    }
}

impl Studio {
    pub(super) fn edit_theme(&mut self) {
        self.guard.changed();
        if self.design.as_ref().is_some_and(WorkingTheme::unchanged) {
            self.guard.saved(self.guard.revision());
        }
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

    pub(super) fn set_design(&mut self, mut opened: Opened, changed: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.colors.reset();
        self.saved_preview = None;
        self.report = opened.report.take();
        self.show_opened(opened, changed, w, cx);
    }

    pub(super) fn show_opened(&mut self, opened: Opened, changed: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Opened { theme, previews, .. } = opened;
        for preview in std::mem::replace(&mut self.previews, previews) {
            let _ = w.drop_image(preview);
        }
        self.controls
            .retain(|key| !matches!(key, StudioControl::Accent(_) | StudioControl::Wallpaper(_)));
        self.error = false;
        self.message.clear();
        if let Some(i) = theme.selected() {
            self.artwork_scroll.scroll_to_item(i);
        }
        self.editor_scroll.set_offset(Default::default());
        self.design = Some(theme);
        if changed {
            self.guard.changed();
        } else {
            self.guard = Default::default();
            self.saved_preview = self.design.as_ref().map(|theme| LiveEdit::design(theme, None));
        }
        self.show_name(w, cx);
        cx.notify();
    }

    pub(super) fn show_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(theme) = &self.design else { return };
        let name = theme.name.clone();
        if self.name.read(cx).value().as_str() != name {
            self.name.update(cx, |field, cx| field.set_value(name, w, cx));
        }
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

    pub(super) fn name_new_theme(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_name(w, cx);
        self.focus_editor(w, cx);
        self.name.update(cx, |field, cx| field.select_all(w, cx));
    }

    pub(super) fn duplicate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(theme) = &mut self.design else { return };
        *theme = theme.duplicate();
        self.edit_theme();
        self.name_new_theme(w, cx);
        self.message = "This copy is new. Name it and save it.".into();
    }

    pub(super) fn make_counterpart(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(theme) = &mut self.design else { return };
        let tone = theme.appearance.opposite().label().to_lowercase();
        if self.guard.is_dirty() {
            self.error = true;
            self.message = format!("Save this theme before making its {tone} counterpart.");
            return;
        }
        *theme = theme.counterpart();
        self.colors.reset();
        self.edit_theme();
        self.name_new_theme(w, cx);
        self.message = format!("This {tone} counterpart is new. Name it and save it.");
    }

    pub(super) fn close_design(&mut self, w: &mut Window) {
        self.design = None;
        self.report = None;
        self.saved_preview = None;
        self.desktop.cancel();
        self.guard = Default::default();
        self.colors.reset();
        for image in self.previews.drain(..) {
            let _ = w.drop_image(image);
        }
        self.controls
            .retain(|key| !matches!(key, StudioControl::Accent(_) | StudioControl::Wallpaper(_)));
        w.set_window_title("Theme Studio");
    }

    pub(super) fn remove_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(theme) = &mut self.design else { return };
        let Some(index) = theme.selected() else { return };
        if theme.remove(index).is_err() {
            return;
        }
        let _ = w.drop_image(self.previews.remove(index));
        if let Some(next) = theme.selected() {
            self.artwork_scroll.scroll_to_item(next);
            self.controls.handle(StudioControl::Wallpaper(next), cx).focus(w, cx);
        } else {
            self.controls.handle(StudioControl::Extract, cx).focus(w, cx);
        }
        self.edit_theme();
        self.message = "Wallpaper removed. The palette stays the same.".into();
    }
}
