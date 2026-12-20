// SPDX-License-Identifier: MIT

use super::{AppearanceState, Theme, Wallpaper};
use crowbar_actions::appearance;
use crowbar_theme::{
    Theme as Design,
    applications::{AppChoice, AppDesign, Application},
};

#[derive(Clone)]
pub(super) struct Draft {
    pub(super) theme: Design,
    pub(super) background: Option<String>,
    pub(super) digest: Option<[u8; 32]>,
}

pub(super) fn preset(design: &Design) -> Option<Theme> {
    let theme = Theme::from(design.appearance);
    if !design.builtin || theme.theme_id() != design.id {
        return None;
    }
    let embedded = theme.builtin();
    (embedded.name == design.name && embedded.colors == design.colors).then_some(theme)
}

pub(super) fn ordered(mut catalog: Vec<Design>) -> Vec<Design> {
    let mut ordered = Vec::with_capacity(catalog.len());
    for theme in Theme::ALL {
        let entry = catalog
            .iter()
            .position(|t| preset(t) == Some(theme))
            .map_or_else(|| theme.builtin(), |index| catalog.remove(index));
        ordered.push(entry);
    }
    ordered.extend(catalog);
    ordered
}

pub(super) fn picture_label(bundled: bool, name: &str) -> String {
    if !bundled {
        return name.to_owned();
    }
    Wallpaper::ALL
        .into_iter()
        .find(|w| w.background_filename() == name)
        .map_or_else(|| crowbar_ui::artwork_title(name), |w| w.label().to_owned())
}

pub(super) fn origin(design: &Design) -> &'static str {
    if !design.builtin {
        "Personal"
    } else if design.root_dir.is_some() {
        "Installed"
    } else {
        "Built-in"
    }
}

impl AppearanceState {
    pub(super) fn app_edited(&self, app: Application) -> bool {
        self.selection
            .personalization
            .as_ref()
            .is_some_and(|draft| draft.edited_apps().any(|edited| edited == app))
    }

    pub(super) fn live_edit(&self) -> Option<appearance::LiveEdit> {
        if self.trial.is_some() || self.load_error || self.preview_paused || !self.has_unsaved_edits() {
            return None;
        }
        let saved = self.latest_revision()?.choice();
        if saved.last_reset() != self.revision.as_ref()?.choice().last_reset() {
            return None;
        }
        let prefs = self.displayed();
        let design = self.chosen_design();
        let mut active = saved.active_without_path();
        if let Some(theme) = design {
            active.theme_id.clone_from(&theme.id);
            active.theme_name.clone_from(&theme.name);
            active.appearance = theme.appearance;
        }
        let colors = self.display_colors(design)?;
        active.studio = prefs.studio;
        active.colors = colors.colors;
        active.contrast = colors.contrast;
        active.visuals = self.visuals();
        active.typography = self.typography();
        active.text_size = self.text_size();
        active.cursor = self.cursor();
        active.icons = self.icons();
        let pinned = self.photo_lock();
        let catalog = self.catalog_draft.as_ref().filter(|_| !pinned);
        let wallpaper = self.selection.wallpaper && !pinned;
        if let Some(photo) = self.pending_photo() {
            active.background = match photo {
                appearance::PhotoEdit::Pin(_) => None,
                appearance::PhotoEdit::FollowBuiltin(_) | appearance::PhotoEdit::FollowSelection => {
                    Some(prefs.wallpaper.background_filename().into())
                }
                appearance::PhotoEdit::FollowTheme { background, .. } => Some(background.clone()),
            };
            active.background_revision = None;
        } else if let Some(draft) = catalog {
            active.background.clone_from(&draft.background);
            active.background_revision = None;
        } else if wallpaper {
            active.background = Some(prefs.wallpaper.background_filename().into());
            active.background_revision = None;
        }
        let mut editor = active.clone();
        if let Some(theme) = self.app_palette(Application::Editor) {
            let display = self.display_colors(Some(&theme))?;
            editor.theme_id.clone_from(&theme.id);
            editor.theme_name.clone_from(&theme.name);
            editor.appearance = theme.appearance;
            editor.colors = display.colors;
            editor.contrast = display.contrast;
            editor.background = None;
            editor.background_revision = None;
        }
        let edit = appearance::LiveEdit::settings(saved.revision(), active, editor, prefs.reduced_motion);
        Some(if let Some(photo) = self.pending_photo() {
            match photo {
                appearance::PhotoEdit::Pin(picture) => edit.personal(picture),
                appearance::PhotoEdit::FollowBuiltin(_) | appearance::PhotoEdit::FollowSelection => edit.builtin(),
                appearance::PhotoEdit::FollowTheme {
                    theme,
                    background,
                    digest,
                } => edit.catalog(theme, background, Some(*digest)),
            }
        } else if let Some(draft) = catalog
            && let Some(name) = &draft.background
        {
            edit.catalog(&draft.theme, name, draft.digest)
        } else if wallpaper || catalog.is_some() {
            edit.builtin()
        } else {
            edit
        })
    }

    pub(super) fn app_edition_changed(&self, app: Application) -> bool {
        let Some(prefs) = self.personalization() else {
            return false;
        };
        let choice = prefs.app(app);
        if matches!(choice, AppChoice::AlwaysDark | AppChoice::AlwaysLight)
            && !self.app_edited(app)
            && self
                .chosen_design()
                .zip(self.latest_revision())
                .is_some_and(|(design, saved)| !saved.choice().matches_theme(design))
        {
            return false;
        }
        !prefs.app_matches(app, self.app_design(choice))
    }

    pub(super) fn app_palette(&self, app: Application) -> Option<Design> {
        let prefs = self.personalization()?;
        if self.app_edition_changed(app) {
            return prefs.app_palette(app);
        }
        match self.app_design(prefs.app(app)) {
            AppDesign::Selected(theme) => Some(theme.clone()),
            _ => None,
        }
    }

    pub(crate) fn accept_preview(&mut self, invitation: &str) -> Option<async_channel::Receiver<()>> {
        let revision = self.latest_revision()?;
        let received = appearance::accept_trial(&self.paths, invitation, revision.choice().revision());
        self.apply_accepted_preview(received)
    }

    pub(crate) fn apply_accepted_preview(
        &mut self,
        received: Result<appearance::EditorTrial, crowbar_actions::ActionError>,
    ) -> Option<async_channel::Receiver<()>> {
        let draft = match received {
            Ok(draft)
                if self.catalog.contains(&draft.design) && draft.owner.info().keeps_photo == self.photo_lock() =>
            {
                draft
            }
            _ => {
                self.error = Some("Could not open that preview. Choose the theme again.".into());
                return None;
            }
        };
        let info = draft.owner.info();
        let background = if info.keeps_photo {
            None
        } else {
            info.background.clone()
        };
        self.stage_design(draft.design, background, draft.digest);
        self.mark_changed();
        let (tx, rx) = async_channel::bounded(1);
        self.trial = draft
            .owner
            .watch_end(move || {
                let _ = tx.try_send(());
            })
            .ok();
        self.trial.as_ref()?;
        Some(rx)
    }

    pub(super) fn design_name(&self, design: &Design) -> String {
        if self
            .catalog
            .iter()
            .chain(&self.shadowed)
            .any(|entry| entry.name == design.name && entry != design)
        {
            format!("{} ({} · {})", design.name, origin(design), design.id)
        } else {
            design.name.clone()
        }
    }

    pub(super) fn saved_name(&self) -> String {
        self.latest_revision()
            .and_then(|rev| self.catalog.iter().find(|entry| rev.choice().matches_theme(entry)))
            .map_or_else(|| self.live_theme.name.clone(), |entry| self.design_name(entry))
    }

    pub(super) fn photo_lock(&self) -> bool {
        self.wallpaper_status()
            .is_some_and(crowbar_theme::wallpaper::Status::pinned)
    }

    fn follows_selection(&self) -> bool {
        matches!(self.selection.photo, Some(appearance::PhotoEdit::FollowSelection))
    }

    pub(super) fn can_reset(&self) -> bool {
        !self.in_flight()
            && !self.load_error
            && self.chosen_design().is_some_and(|design| self.catalog.contains(design))
    }

    pub(super) fn reset_selection(&mut self) -> bool {
        let Some(theme) = self.chosen_design().filter(|_| self.can_reset()).cloned() else {
            return false;
        };
        self.set_theme_accent(None);
        self.edit_cursor(crowbar_theme::cursor::CursorEdits {
            reset: Some(crowbar_theme::cursor::Reset::Both),
            ..Default::default()
        });
        self.edit_icons(crowbar_theme::icons::IconEdits {
            reset: Some(crowbar_theme::icons::Reset::Both),
            ..Default::default()
        });
        self.edit_fonts(crowbar_theme::typography::FontEdits {
            reset: Some(crowbar_theme::typography::Reset::Both),
            ..Default::default()
        });
        let locked = self.photo_lock();
        let first = theme.backgrounds.first();
        let at_default = !self.follows_selection()
            && self
                .revision
                .as_ref()
                .is_some_and(|base| base.choice().matches_theme(&theme))
            && self.latest_revision().is_some_and(|current| {
                current.choice().matches_theme(&theme)
                    && (locked || current.selected_background() == first.map(String::as_str))
            });
        self.catalog_draft = None;
        self.draft.theme = self.baseline().theme;
        self.draft.wallpaper = self.baseline().wallpaper;
        self.selection.theme = false;
        self.selection.wallpaper = false;
        if !at_default {
            if let Some(preset) = preset(&theme) {
                self.select_theme(preset);
                if !locked && first.is_some() {
                    self.choose_picture(0, None);
                }
            } else {
                let background = if locked { None } else { first.cloned() };
                self.stage_design(theme, background, None);
            }
        }
        self.mark_changed();
        true
    }

    pub(super) fn selected_picture(&self) -> Option<&str> {
        if self.photo_lock() {
            return None;
        }
        if let Some(edit) = self.pending_photo() {
            return match edit {
                appearance::PhotoEdit::Pin(_) => None,
                appearance::PhotoEdit::FollowBuiltin(_) | appearance::PhotoEdit::FollowSelection => {
                    Some(self.latest().wallpaper.background_filename())
                }
                appearance::PhotoEdit::FollowTheme { background, .. } => Some(background),
            };
        }
        if let Some(draft) = &self.catalog_draft {
            return draft.background.as_deref();
        }
        let design = self.chosen_design()?;
        let latest = self.latest_revision()?;
        let name =
            if preset(design).is_some() && (self.selection.wallpaper || latest.choice().wallpaper_info().is_none()) {
                Wallpaper::ALL
                    .into_iter()
                    .find(|wallpaper| self.wallpaper_selected(*wallpaper))?
                    .background_filename()
            } else if latest.choice().matches_theme(design) {
                latest.selected_background()?
            } else {
                return None;
            };
        design.backgrounds.iter().any(|bg| bg == name).then_some(name)
    }

    pub(super) fn choose_design(&mut self, index: usize) -> bool {
        let Some(theme) = self.catalog.get(index).cloned() else {
            return false;
        };
        if self.in_flight() || self.chosen_design() == Some(&theme) {
            return false;
        }
        if let Some(preset) = preset(&theme) {
            let remembered = self
                .latest_revision()
                .map(appearance::AppearanceRevision::choice)
                .filter(|saved| !self.photo_lock() && (self.follows_selection() || !saved.matches_theme(&theme)))
                .and_then(|saved| {
                    saved
                        .background_for(&theme)
                        .or_else(|| theme.backgrounds.first().map(String::as_str))
                })
                .and_then(|name| theme.backgrounds.iter().position(|entry| entry == name));
            let changed = self.select_theme(preset);
            if let Some(index) = remembered {
                self.choose_picture(index, None);
            }
            return changed;
        }
        let background = if self.photo_lock() {
            None
        } else {
            self.latest_revision()
                .and_then(|rev| rev.choice().background_for(&theme))
                .map(str::to_owned)
                .or_else(|| theme.backgrounds.first().cloned())
        };
        if !self.follows_selection()
            && self
                .latest_revision()
                .is_some_and(|rev| rev.choice().matches_theme(&theme))
            && self
                .revision
                .as_ref()
                .is_some_and(|rev| rev.choice().matches_theme(&theme))
        {
            self.catalog_draft = None;
            self.selection.theme = false;
            self.selection.wallpaper = false;
            self.draft.theme = self.baseline().theme;
            self.draft.wallpaper = self.baseline().wallpaper;
        } else {
            self.stage_design(theme, background, None);
        }
        self.update_edited_tones();
        self.mark_changed();
        true
    }

    pub(super) fn stage_picture(&mut self, edit: Option<appearance::PhotoEdit>) {
        self.selection.photo = edit;
        if self.selection.theme
            && !self.selection.wallpaper
            && !self.photo_lock()
            && let Some(design) = self.chosen_design()
            && let Some(index) = self
                .latest_revision()
                .and_then(|saved| saved.choice().background_for(design))
                .or_else(|| design.backgrounds.first().map(String::as_str))
                .and_then(|name| design.backgrounds.iter().position(|image| image == name))
        {
            self.choose_picture(index, None);
        }
        self.mark_changed();
    }

    pub(super) fn finish_picture(
        &mut self,
        result: Option<Result<appearance::PhotoEdit, appearance::AppearanceError>>,
        preview_epoch: u64,
    ) {
        self.busy = false;
        self.status.clear();
        match result {
            Some(Ok(edit)) => {
                if self
                    .external
                    .as_ref()
                    .zip(self.revision.as_ref())
                    .is_some_and(|(latest, base)| {
                        latest.choice().wallpaper_status() != base.choice().wallpaper_status()
                    })
                {
                    self.error = Some("The desktop changed. Review the wallpaper and try again.".into());
                } else {
                    let had_draft = self.has_unsaved_edits();
                    self.stage_picture(Some(edit));
                    if self.preview_epoch != preview_epoch {
                        self.preview_paused = true;
                        if had_draft {
                            self.status = super::PREVIEW_ENDED.into();
                        }
                    }
                    return;
                }
            }
            Some(Err(error)) => {
                self.finish_save(Err(error));
            }
            None => {}
        }
        if !self.has_unsaved_edits()
            && let Some(current) = self.external.take()
        {
            self.adopt(current);
        }
    }

    pub(super) fn choose_picture(&mut self, index: usize, digest: Option<[u8; 32]>) -> bool {
        if self.in_flight() || self.load_error {
            return false;
        }
        if self.photo_lock() {
            self.status = "Unpin your picture to choose a theme wallpaper.".into();
            return false;
        }
        let Some(theme) = self.chosen_design().cloned() else {
            return false;
        };
        let Some(background) = theme.backgrounds.get(index).cloned() else {
            return false;
        };
        if preset(&theme).is_some()
            && let Some(wallpaper) = Wallpaper::ALL
                .into_iter()
                .find(|w| w.background_filename() == background)
        {
            return self.select_wallpaper(wallpaper);
        }
        self.stage_design(theme, Some(background), digest);
        self.mark_changed();
        true
    }

    fn stage_design(&mut self, theme: Design, background: Option<String>, digest: Option<[u8; 32]>) {
        self.draft.theme = theme.appearance.into();
        self.draft.wallpaper = self.baseline().wallpaper;
        self.selection.theme = true;
        self.selection.wallpaper = background.is_some();
        self.catalog_draft = Some(Draft {
            theme,
            background,
            digest,
        });
    }
}
