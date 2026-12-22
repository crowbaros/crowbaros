// SPDX-License-Identifier: MIT

use super::personalization::{
    AccentChange, AccentChanges, AppSelections, CursorChange, CursorChanges, FontChange, FontChanges, IconChange,
    IconChanges,
};
use super::{
    AppearanceField, AppearanceLock, Artwork, CatalogBackground, Design, Head, SavedAppearance, ThemeStore, Wallpaper,
    committed, retention, wallpaper,
};
use crate::applications::{AppChoices, Application};
use crate::cursor::Cursor;
use crate::icons::Icons;
use crate::personalization::{Accent, Resolved, Source};
use crate::style::{StyleEdits, StyleSettings};
use crate::typography::{TextSize, Typography};
use chrono::{DateTime, FixedOffset, Local};
use serde::{Deserialize, Serialize};
use std::io;

/// Which operation committed this change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeSource {
    Appearance,
    Theme,
    Profile,
    Wallpaper,
    Restore,
    Undo,
    Reset,
}

/// Local choices without source paths or picture data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryValues {
    #[serde(default, skip_serializing_if = "AppChoices::is_empty")]
    pub apps: AppChoices,
    #[serde(default)]
    pub visuals: StyleSettings,
    #[serde(default, skip_serializing_if = "Typography::is_default")]
    pub typography: Typography,
    #[serde(default, skip_serializing_if = "Icons::is_default")]
    pub icons: Icons,
    #[serde(default, skip_serializing_if = "Cursor::is_default")]
    pub cursor: Cursor,
    pub theme_id: String,
    pub personal_theme: bool,
    pub accent: Resolved<Accent>,
    pub theme_accent: Option<Accent>,
    pub background: Option<String>,
    pub background_revision: Option<String>,
    pub wallpaper: Wallpaper,
    pub picture: Option<wallpaper::Info>,
    pub studio: bool,
    pub reduced_motion: bool,
    #[serde(default)]
    pub high_contrast: bool,
    #[serde(default)]
    pub text_size: TextSize,
}

impl HistoryValues {
    pub fn masked_accent(&self) -> Option<String> {
        (self.accent.choice_source == Source::Locked).then(|| Accent::adjustment_label(self.theme_accent))
    }
}

impl From<&SavedAppearance> for HistoryValues {
    fn from(saved: &SavedAppearance) -> Self {
        Self {
            apps: saved
                .personalization
                .apps
                .iter()
                .map(|(&app, value)| (app, value.choice.clone()))
                .collect(),
            visuals: saved.personalization.visuals,
            typography: saved.typography(),
            icons: saved.icons(),
            cursor: saved.cursor(),
            theme_id: saved.design.theme_id.clone(),
            personal_theme: saved.design.personal_theme,
            accent: saved.accent(),
            theme_accent: saved.accents().adjustment,
            background: saved.background.filename.clone(),
            background_revision: saved.background.revision.clone(),
            wallpaper: saved.artwork.wallpaper,
            picture: saved.wallpaper_info().cloned(),
            studio: saved.studio,
            reduced_motion: saved.reduced_motion,
            high_contrast: saved.high_contrast,
            text_size: saved.text_size,
        }
    }
}

/// A committed change that the person can restore or undo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub revision: u64,
    pub pinned: bool,
    pub unix_seconds: u64,
    pub local_time: Option<DateTime<FixedOffset>>,
    pub source: ChangeSource,
    pub from_agent: bool,
    pub fields: Vec<AppearanceField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accent_changes: Vec<AccentChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub font_changes: Vec<FontChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub icon_changes: Vec<IconChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cursor_changes: Vec<CursorChange>,
    pub before: HistoryValues,
    pub after: HistoryValues,
}

impl HistoryEntry {
    /// Whether this entry stays in history without a pin at the reviewed revision.
    pub fn retained_without_pin(&self, current: u64) -> bool {
        (retention::oldest_recent(current)..=current).contains(&self.revision)
    }
}

/// A page of matching changes and their count across the same retained history.
#[derive(Default)]
pub struct HistoryMatches {
    pub current_revision: u64,
    pub total: usize,
    pub entries: Vec<HistoryEntry>,
    pub next_before: Option<u64>,
}

/// A proposed history change tied to its starting revision and retained record.
#[derive(Debug)]
pub struct HistoryPlan {
    base: String,
    revision: u64,
    record: String,
    source: ChangeSource,
    source_from_agent: bool,
    replacement: Option<Box<SavedAppearance>>,
    next: SavedAppearance,
    fields: Vec<AppearanceField>,
    conflicts: Vec<AppearanceField>,
    accent_conflicts: Vec<AccentChange>,
    font_conflicts: Vec<FontChange>,
    icon_conflicts: Vec<IconChange>,
    cursor_conflicts: Vec<CursorChange>,
}

impl HistoryPlan {
    fn undo(
        store: &ThemeStore,
        current: &SavedAppearance,
        head: &Head,
        record: String,
        saved: SavedAppearance,
        reviewed: Option<u64>,
    ) -> io::Result<Self> {
        let mut all = saved.before.clone();
        all.apps.retain(|&app, _| {
            !saved.before.automatic_tone(app, &saved) || saved.personalization.same_app(app, &current.personalization)
        });
        let mut undo = all.clone();
        let conflicts = match reviewed {
            Some(expected) if expected != head.revision => return Err(stale()),
            Some(_) => Vec::new(),
            None => undo.exclude_overlaps(&saved, current),
        };
        let mut withheld = saved.before.accents.clone();
        withheld.exclude_overlaps(&undo.accents);
        let mut skipped_fonts = saved.before.fonts.clone();
        let mut skipped_icons = saved.before.icons.clone();
        let mut skipped_cursor = saved.before.cursor.clone();
        skipped_fonts.exclude_overlaps(&undo.fonts);
        skipped_icons.exclude_overlaps(&undo.icons);
        skipped_cursor.exclude_overlaps(&undo.cursor);
        let next = undo.reverse(store, &saved, current)?;
        let replacement = if conflicts.is_empty() {
            None
        } else {
            Some(Box::new(all.reverse(store, &saved, current)?))
        };
        Ok(HistoryPlan {
            base: head.record.clone(),
            revision: saved.revision,
            record,
            source: ChangeSource::Undo,
            source_from_agent: saved.from_agent,
            replacement,
            fields: Before::between(current, &next).fields(&next),
            conflicts,
            accent_conflicts: withheld.describe(&current.personalization),
            font_conflicts: skipped_fonts.describe(&current.personalization),
            icon_conflicts: skipped_icons.describe(&current.personalization),
            cursor_conflicts: skipped_cursor.describe(&current.personalization),
            next,
        })
    }

    /// Whether the retained change was marked as an Agent edit.
    pub fn source_from_agent(&self) -> bool {
        self.source_from_agent
    }

    /// The choice that reversing all fields, including overlaps, would produce.
    pub fn proposed_choice(&self) -> &SavedAppearance {
        self.replacement.as_deref().unwrap_or(&self.next)
    }

    pub fn fields(&self) -> &[AppearanceField] {
        &self.fields
    }

    pub fn conflicts(&self) -> &[AppearanceField] {
        &self.conflicts
    }

    pub fn accent_changes(&self, current: &SavedAppearance) -> Vec<AccentChange> {
        self.next.accent_changes_from(current)
    }

    pub fn accent_conflicts(&self) -> &[AccentChange] {
        &self.accent_conflicts
    }

    pub fn font_changes(&self, current: &SavedAppearance) -> Vec<FontChange> {
        self.next.font_changes_from(current)
    }

    pub fn font_conflicts(&self) -> &[FontChange] {
        &self.font_conflicts
    }
    pub fn icon_changes(&self, current: &SavedAppearance) -> Vec<IconChange> {
        self.next.icon_changes_from(current)
    }

    pub fn icon_conflicts(&self) -> &[IconChange] {
        &self.icon_conflicts
    }
    pub fn cursor_changes(&self, current: &SavedAppearance) -> Vec<CursorChange> {
        self.next.cursor_changes_from(current)
    }

    pub fn cursor_conflicts(&self) -> &[CursorChange] {
        &self.cursor_conflicts
    }

    /// Installed pictures needed to apply a choice and, for a restore, undo it.
    pub fn builtin_wallpapers(&self, current: &SavedAppearance) -> impl Iterator<Item = Wallpaper> {
        let installed = |choice: &SavedAppearance| choice.artwork.picture.is_none().then_some(choice.artwork.wallpaper);
        let next = installed(&self.next);
        let undo =
            installed(current).filter(|&wallpaper| self.source == ChangeSource::Restore && Some(wallpaper) != next);
        next.into_iter().chain(undo)
    }

    pub fn reduced_motion(&self) -> bool {
        self.next.preferences().skip_transitions()
    }
}

fn stale() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "The appearance changed. Review the latest revision.",
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Before {
    design: Option<Design>,
    #[serde(default, skip_serializing_if = "AppSelections::is_empty")]
    apps: AppSelections,
    #[serde(default, skip_serializing_if = "StyleEdits::is_empty")]
    visuals: StyleEdits,
    #[serde(default, skip_serializing_if = "FontChanges::is_empty")]
    fonts: FontChanges,
    #[serde(default, skip_serializing_if = "IconChanges::is_empty")]
    icons: IconChanges,
    #[serde(default, skip_serializing_if = "CursorChanges::is_empty")]
    cursor: CursorChanges,
    #[serde(default, skip_serializing_if = "AccentChanges::is_empty")]
    accents: AccentChanges,
    background: Option<CatalogBackground>,
    pub(super) artwork: Option<Artwork>,
    studio: Option<bool>,
    reduced_motion: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    high_contrast: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_size: Option<TextSize>,
}

impl Before {
    pub(super) fn validate(&self) -> io::Result<()> {
        super::Personalization::validate_apps(&self.apps)?;
        self.accents.validate()?;
        self.fonts.validate()?;
        self.icons.validate()?;
        self.cursor.validate()?;
        if let Some(design) = &self.design {
            design.validate()?;
        }
        if let Some(background) = &self.background {
            background.validate()?;
        }
        if let Some(artwork) = &self.artwork {
            artwork.validate()?;
        }
        Ok(())
    }

    pub(super) fn between(old: &SavedAppearance, new: &SavedAppearance) -> Self {
        let theme = old.design != new.design;
        let background = old.background != new.background;
        let wallpaper = old.artwork != new.artwork || (!theme && background);
        Self {
            design: theme.then(|| old.design.clone()),
            apps: old.personalization.app_edits_from(&new.personalization),
            visuals: StyleEdits::between(new.personalization.visuals, old.personalization.visuals),
            fonts: FontChanges::between(&new.personalization, &old.personalization),
            icons: IconChanges::between(&new.personalization, &old.personalization),
            cursor: CursorChanges::between(&new.personalization, &old.personalization),
            accents: AccentChanges::between(&new.personalization, &old.personalization),
            background: (theme || background).then(|| old.background.clone()),
            artwork: wallpaper.then(|| old.artwork.clone()),
            studio: (old.studio != new.studio).then_some(old.studio),
            reduced_motion: (old.reduced_motion != new.reduced_motion).then_some(old.reduced_motion),
            high_contrast: (old.high_contrast != new.high_contrast).then_some(old.high_contrast),
            text_size: (old.text_size != new.text_size).then_some(old.text_size),
        }
    }

    fn automatic_tone(&self, app: Application, after: &SavedAppearance) -> bool {
        self.design.is_some()
            && self
                .apps
                .get(&app)
                .is_some_and(|prior| prior.choice.follows_tone() && &prior.choice == after.personalization.app(app))
    }

    fn fields(&self, after: &SavedAppearance) -> Vec<AppearanceField> {
        [
            self.design.as_ref().map(|_| AppearanceField::Theme),
            (!self.accents.is_empty()).then_some(AppearanceField::Accent),
            self.artwork.as_ref().map(|_| AppearanceField::Wallpaper),
            self.studio.map(|_| AppearanceField::Studio),
            self.reduced_motion.map(|_| AppearanceField::ReducedMotion),
            self.high_contrast.map(|_| AppearanceField::HighContrast),
            self.text_size.map(|_| AppearanceField::TextSize),
        ]
        .into_iter()
        .flatten()
        .chain(
            self.apps
                .keys()
                .copied()
                .filter(|&app| !self.automatic_tone(app, after))
                .map(AppearanceField::App),
        )
        .chain(self.visuals.fields().map(AppearanceField::Visual))
        .chain(self.fonts.fields())
        .chain(self.icons.fields())
        .chain(self.cursor.fields())
        .collect()
    }

    fn apply(&self, choice: &mut SavedAppearance) {
        for (&app, value) in &self.apps {
            choice.personalization.set_selection(app, value.clone());
        }
        self.accents.apply(&mut choice.personalization);
        self.fonts.apply(&mut choice.personalization);
        self.icons.apply(&mut choice.personalization);
        self.cursor.apply(&mut choice.personalization);
        self.visuals.apply(&mut choice.personalization.visuals);
        if let Some(design) = &self.design {
            choice.design.clone_from(design);
        }
        if let Some(background) = &self.background {
            choice.background.clone_from(background);
        }
        if let Some(artwork) = &self.artwork {
            choice.artwork.clone_from(artwork);
        }
        if let Some(studio) = self.studio {
            choice.studio = studio;
        }
        if let Some(reduced_motion) = self.reduced_motion {
            choice.reduced_motion = reduced_motion;
        }
        if let Some(high_contrast) = self.high_contrast {
            choice.high_contrast = high_contrast;
        }
        if let Some(text_size) = self.text_size {
            choice.text_size = text_size;
        }
    }

    fn reverse(
        mut self,
        store: &ThemeStore,
        saved: &SavedAppearance,
        current: &SavedAppearance,
    ) -> io::Result<SavedAppearance> {
        let mut next = current.clone();
        let combine = match (self.design.is_some(), self.artwork.is_some()) {
            (true, false) => saved.artwork != current.artwork,
            (false, true) if saved.design != current.design => {
                self.background = None;
                true
            }
            _ => false,
        };
        self.apply(&mut next);
        let restored_context = saved.before.design.as_ref().unwrap_or(&saved.design) != &next.design;
        let retained_context = !next.same_design(current);
        next.resolve_apps(store, &Default::default(), |app| {
            if self.apps.contains_key(&app) {
                restored_context
            } else {
                retained_context
            }
        })?;
        if combine && next.artwork.picture.is_none() && next.matches_theme(&next.preferences().theme.builtin()) {
            next.background = CatalogBackground {
                filename: Some(next.artwork.wallpaper.background_filename().to_owned()),
                revision: None,
                bundled: false,
            };
        }
        Ok(next)
    }

    fn exclude_overlaps(&mut self, saved: &SavedAppearance, current: &SavedAppearance) -> Vec<AppearanceField> {
        let mut conflicts = Vec::new();
        let later = Self::between(saved, current);
        for &app in later.apps.keys() {
            if !later.automatic_tone(app, current) && self.apps.remove(&app).is_some() {
                conflicts.push(AppearanceField::App(app));
            }
        }
        if self.accents.exclude_overlaps(&later.accents) {
            conflicts.push(AppearanceField::Accent);
        }
        let theme = self.design.is_some();
        if later.design.is_some() && theme {
            self.apps.retain(|&app, _| !saved.before.automatic_tone(app, saved));
            self.design = None;
            self.background = None;
            conflicts.push(AppearanceField::Theme);
        }
        if self.artwork.is_some() && later.artwork.is_some() {
            self.artwork = None;
            if !theme {
                self.background = None;
            }
            conflicts.push(AppearanceField::Wallpaper);
        }
        if later.studio.is_some() && self.studio.take().is_some() {
            conflicts.push(AppearanceField::Studio);
        }
        if later.reduced_motion.is_some() && self.reduced_motion.take().is_some() {
            conflicts.push(AppearanceField::ReducedMotion);
        }
        if later.high_contrast.is_some() && self.high_contrast.take().is_some() {
            conflicts.push(AppearanceField::HighContrast);
        }
        if later.text_size.is_some() && self.text_size.take().is_some() {
            conflicts.push(AppearanceField::TextSize);
        }
        conflicts.extend(
            self.visuals
                .exclude_overlaps(later.visuals)
                .into_iter()
                .map(AppearanceField::Visual),
        );
        conflicts.extend(self.fonts.exclude_overlaps(&later.fonts));
        conflicts.extend(self.icons.exclude_overlaps(&later.icons));
        conflicts.extend(self.cursor.exclude_overlaps(&later.cursor));
        conflicts
    }
}

impl SavedAppearance {
    pub(in crate::store) fn previous_desktop(&self) -> crate::ActiveTheme {
        let mut prior = self.clone();
        self.before.apply(&mut prior);
        prior.active_without_path()
    }

    pub fn changed_app_choices(&self) -> bool {
        !self.before.apps.is_empty()
    }

    pub(in crate::store) fn changed_apps_only(&self) -> Option<Vec<crate::applications::Application>> {
        let edits = &self.before;
        (!edits.apps.is_empty()
            && edits.design.is_none()
            && edits.studio.is_none()
            && edits.high_contrast.is_none()
            && edits.text_size.is_none()
            && edits.accents.is_empty())
        .then(|| edits.apps.keys().copied().collect())
    }

    fn font_changes_from(&self, prior: &Self) -> Vec<FontChange> {
        FontChanges::between(&prior.personalization, &self.personalization).describe(&prior.personalization)
    }
    fn icon_changes_from(&self, prior: &Self) -> Vec<IconChange> {
        IconChanges::between(&prior.personalization, &self.personalization).describe(&prior.personalization)
    }
    fn cursor_changes_from(&self, prior: &Self) -> Vec<CursorChange> {
        CursorChanges::between(&prior.personalization, &self.personalization).describe(&prior.personalization)
    }

    fn accent_changes_from(&self, prior: &Self) -> Vec<AccentChange> {
        AccentChanges::between(&prior.personalization, &self.personalization).describe(&prior.personalization)
    }

    fn retain_other_adjustments(&mut self, current: &Self) {
        let selected = self.accents();
        let mut next = current.personalization.clone();
        next.apps.clone_from(&self.personalization.apps);
        next.visuals = self.personalization.visuals;
        next.locked_accent = selected.locked;
        next.set_accent(&*self, selected.adjustment);
        next.set_typography(&*self, self.typography());
        next.set_icons(&*self, self.icons());
        next.set_cursor(&*self, self.cursor());
        self.personalization = next;
    }

    fn summary(&self, pinned: bool) -> HistoryEntry {
        let mut prior = self.clone();
        self.before.apply(&mut prior);
        HistoryEntry {
            revision: self.revision,
            pinned,
            unix_seconds: self.unix_seconds,
            local_time: i64::try_from(self.unix_seconds)
                .ok()
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
                .map(|instant| instant.with_timezone(&Local).fixed_offset()),
            source: self.source,
            from_agent: self.from_agent,
            fields: self.before.fields(self),
            accent_changes: self.accent_changes_from(&prior),
            font_changes: self.font_changes_from(&prior),
            icon_changes: self.icon_changes_from(&prior),
            cursor_changes: self.cursor_changes_from(&prior),
            before: HistoryValues::from(&prior),
            after: HistoryValues::from(self),
        }
    }
}

impl ThemeStore {
    /// List committed changes from newest to oldest without taking the writer lock.
    pub fn appearance_history(&self) -> io::Result<Vec<HistoryEntry>> {
        self.appearance_history_page(None, usize::MAX)
            .map(|(entries, _)| entries)
    }

    fn read_history<T>(
        &self,
        read: impl Fn(&std::path::Path, &Head, SavedAppearance) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        let dir = self.appearance_directory();
        for _ in 0..8 {
            let Some((head, current)) = committed(&dir)? else {
                return Ok(None);
            };
            match read(&dir, &head, current) {
                Ok(result) => return Ok(Some(result)),
                Err(error) if committed(&dir)?.is_some_and(|(latest, _)| latest == head) => return Err(error),
                Err(_) => (),
            }
        }
        Err(stale())
    }

    /// Read one retained choice for comparison, without opening its wallpaper.
    pub fn history_choice(&self, revision: u64) -> io::Result<SavedAppearance> {
        self.read_history(|dir, head, _| {
            retention::retained(dir, head, revision..=revision)?
                .pop()
                .map(|(_, choice)| choice)
                .ok_or_else(not_retained)
        })?
        .ok_or_else(not_retained)
    }

    /// Prepare a read-only comparison against one retained snapshot without taking the writer lock.
    pub fn review_undo(&self, revision: u64) -> io::Result<(SavedAppearance, HistoryPlan)> {
        self.read_history(|dir, head, current| {
            let (record, saved) = retention::retained(dir, head, revision..=revision)?
                .pop()
                .ok_or_else(not_retained)?;
            let plan = HistoryPlan::undo(self, &current, head, record, saved, None)?;
            plan.next.wallpaper_bytes(self)?;
            Ok((current, plan))
        })?
        .ok_or_else(not_retained)
    }

    /// Read at most a page of local history and return the exclusive cursor for any older entries.
    pub fn appearance_history_page(
        &self,
        before: Option<u64>,
        limit: usize,
    ) -> io::Result<(Vec<HistoryEntry>, Option<u64>)> {
        self.read_history(|dir, head, _| {
            let Some((range, next_before)) = retention::page(head, before, limit) else {
                return Ok((Vec::new(), None));
            };
            let page = retention::retained(dir, head, range)?
                .into_iter()
                .map(|(_, saved)| saved.summary(head.pins.contains_key(&saved.revision)))
                .collect();
            Ok((page, next_before))
        })
        .map(Option::unwrap_or_default)
    }

    /// Search a single committed reference. Count all matches, even beyond the requested page.
    pub fn search_appearance_history(
        &self,
        before: Option<u64>,
        limit: usize,
        matches: impl Fn(&HistoryEntry) -> bool,
    ) -> io::Result<HistoryMatches> {
        self.read_history(|dir, head, _| {
            let mut page = HistoryMatches {
                current_revision: head.revision,
                ..HistoryMatches::default()
            };
            retention::visit(dir, head, 1..=head.revision, |_, saved| {
                let entry = saved.summary(head.pins.contains_key(&saved.revision));
                if !matches(&entry) {
                    return;
                }
                page.total += 1;
                if before.is_some_and(|cursor| entry.revision >= cursor) {
                    return;
                }
                if page.entries.len() < limit {
                    page.entries.push(entry);
                } else {
                    page.next_before = page.entries.last().map(|last| last.revision);
                }
            })?;
            Ok(page)
        })
        .map(Option::unwrap_or_default)
    }
}

fn not_retained() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "That appearance revision is not retained.")
}

impl AppearanceLock {
    fn history_head(&self) -> io::Result<Head> {
        self.verify_current()?.ok_or_else(not_retained)
    }

    fn retained_change(&self, head: &Head, revision: u64) -> io::Result<(String, SavedAppearance)> {
        retention::retained(&self.store.appearance_directory(), head, revision..=revision)?
            .pop()
            .ok_or_else(not_retained)
    }

    /// Keep a committed change past the most recent thirty, or release that pin.
    pub fn set_pinned(&mut self, revision: u64, pinned: bool) -> io::Result<()> {
        let head = self.history_head()?;
        let mut updated = head.clone();
        if pinned {
            let (record, _) = self.retained_change(&head, revision)?;
            if head.pins.contains_key(&revision) {
                return Ok(());
            }
            if updated.pins.len() >= retention::MAX_PINS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Unpin a saved appearance before pinning another.",
                ));
            }
            updated.pins.insert(revision, record);
        } else if updated.pins.remove(&revision).is_none() {
            self.retained_change(&head, revision)?;
            return Ok(());
        }
        if self.verify_current()?.as_ref() != Some(&head) {
            return Err(super::invalid("The appearance changed before the pin could be saved."));
        }
        let dir = self.store.appearance_directory();
        updated.publish(&dir)?;
        if !pinned {
            let _ = retention::prune(&dir, &updated);
        }
        Ok(())
    }

    /// Remove an unpinned prior change without advancing the active revision.
    pub fn remove_history(&mut self, revision: u64) -> io::Result<()> {
        let head = self.history_head()?;
        if revision == head.revision {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The current appearance must stay in history.",
            ));
        }
        if head.pins.contains_key(&revision) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unpin the appearance before removing it.",
            ));
        }
        let (_, saved) = self.retained_change(&head, revision)?;
        let mut updated = head.clone();
        updated.removed.insert(revision, saved.previous);
        if self.verify_current()?.as_ref() != Some(&head) {
            return Err(stale());
        }
        let dir = self.store.appearance_directory();
        updated.publish(&dir)?;
        let _ = retention::prune(&dir, &updated);
        Ok(())
    }

    /// Prepare the exact saved design and artwork, independent of the current catalog.
    pub fn prepare_restore(&self, revision: u64) -> io::Result<HistoryPlan> {
        let head = self.history_head()?;
        let (record, mut next) = self.retained_change(&head, revision)?;
        next.retain_other_adjustments(&self.current);
        next.wallpaper_bytes(&self.store)?;
        Ok(HistoryPlan {
            base: head.record,
            revision,
            record,
            source: ChangeSource::Restore,
            source_from_agent: next.from_agent,
            replacement: None,
            fields: Before::between(&self.current, &next).fields(&next),
            conflicts: Vec::new(),
            accent_conflicts: Vec::new(),
            font_conflicts: Vec::new(),
            icon_conflicts: Vec::new(),
            cursor_conflicts: Vec::new(),
            next,
        })
    }

    /// Reverse the fields changed by a retained edit while preserving later unrelated choices.
    pub fn prepare_undo(&self, revision: u64) -> io::Result<HistoryPlan> {
        self.undo(revision, None)
    }

    /// Include overlapping fields only if the active revision is the one the person reviewed.
    pub fn prepare_undo_including_conflicts(&self, revision: u64, expected_revision: u64) -> io::Result<HistoryPlan> {
        self.undo(revision, Some(expected_revision))
    }

    fn undo(&self, revision: u64, reviewed: Option<u64>) -> io::Result<HistoryPlan> {
        let head = self.history_head()?;
        let (record, saved) = self.retained_change(&head, revision)?;
        let plan = HistoryPlan::undo(&self.store, &self.current, &head, record, saved, reviewed)?;
        plan.next.wallpaper_bytes(&self.store)?;
        Ok(plan)
    }

    /// Publish only the planned changes as one new revision. An empty plan leaves the store unchanged.
    pub fn apply_history(&mut self, plan: HistoryPlan) -> io::Result<()> {
        self.staged = None;
        let head = self.history_head()?;
        let (record, _) = self.retained_change(&head, plan.revision)?;
        if head.record != plan.base || record != plan.record {
            return Err(stale());
        }
        if plan.fields.is_empty() {
            return Ok(());
        }
        let mut next = plan.next;
        next.personalization.check_capacity()?;
        next.generation = self.current.generation.saturating_add(1);
        self.save(next, plan.source, None)
    }
}
