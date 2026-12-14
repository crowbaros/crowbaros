// SPDX-License-Identifier: MIT
use super::{Studio, StudioControl};
use crowbar_fs::FileTarget;
use crowbar_theme::{extract, images};
use gpui::{Context, Focusable, RenderImage, Window};
use std::{path::Path, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    Source,
    Extra,
}

pub(super) struct Artwork {
    pub(super) file: FileTarget,
    pub(super) preview: Arc<RenderImage>,
}

impl Artwork {
    fn read(path: &Path) -> Result<(Self, Vec<u32>), String> {
        let file = path
            .canonicalize()
            .and_then(|path| FileTarget::inspect(&path))
            .map_err(|_| "Choose an image you can open.")?;
        let pixels = images::load(file.path())?;
        file.verify().map_err(|_| "The image changed. Choose it again.")?;
        let candidates = extract::dominant_colors(pixels.as_raw())?;
        let thumb = images::thumbnail_from_pixels(pixels);
        let preview = crowbar_ui::render_image_from_rgba(thumb.width(), thumb.height(), thumb.into_raw())
            .ok_or("Could not show this image.")?;
        Ok((Self { file, preview }, candidates))
    }

    pub(super) fn name(&self) -> String {
        self.file
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

impl Studio {
    pub(super) fn update_title(&self, w: &mut Window) {
        let count = self.backgrounds.len();
        let label = if count == 1 { "wallpaper" } else { "wallpapers" };
        w.set_window_title(&format!("{count} {label} — Theme Studio"));
    }

    pub(super) fn choose(&mut self, kind: Pick, w: &mut Window, cx: &mut Context<Self>) {
        let extra = kind == Pick::Extra;
        if extra && (self.backgrounds.is_empty() || self.backgrounds.len() >= 16) {
            return;
        }
        self.busy = true;
        self.confirm_delete = None;
        let answer = crowbar_ui::choose_file(if extra { "Add" } else { "Choose" }, cx);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = match answer.await {
                Ok(Some(path)) => {
                    cx.background_executor()
                        .spawn(async move { Artwork::read(&path).map(Some) })
                        .await
                }
                Ok(None) => Ok(None),
                Err(reason) => Err(reason.to_owned()),
            };
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                let control = if extra {
                    StudioControl::AddBackground
                } else {
                    StudioControl::Extract
                };
                s.controls.handle(control, cx).focus(w, cx);
                match result {
                    Ok(None) => (),
                    Err(error) => {
                        s.message = error;
                        s.error = true;
                    }
                    Ok(Some((item, candidates))) => {
                        s.error = false;
                        if s.backgrounds
                            .iter()
                            .enumerate()
                            .any(|(i, old)| (extra || i != s.selected) && old.file.path() == item.file.path())
                        {
                            s.message = "This picture is already in the theme.".into();
                        } else {
                            s.draft.changed();
                            if extra {
                                s.backgrounds.push(item);
                                s.selected = s.backgrounds.len() - 1;
                                s.message = "Wallpaper added. The selected picture will appear first.".into();
                            } else {
                                if s.backgrounds.is_empty() {
                                    s.backgrounds.push(item);
                                } else {
                                    let old = std::mem::replace(&mut s.backgrounds[s.selected], item);
                                    let _ = w.drop_image(old.preview);
                                }
                                s.controls.retain(|key| !matches!(key, StudioControl::Accent(_)));
                                s.candidates = candidates;
                                s.chosen_accent = s.candidates[0];
                                s.colors = extract::palette_from_accent(s.chosen_accent, s.appearance);
                                s.name.read(cx).focus_handle(cx).focus(w, cx);
                                s.message = "Choose an accent and name your theme.".into();
                            }
                            if extra && s.backgrounds.len() == 16 {
                                s.controls.handle(StudioControl::Wallpaper(s.selected), cx).focus(w, cx);
                            }
                            s.update_title(w);
                            s.artwork_scroll.scroll_to_item(s.selected);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
