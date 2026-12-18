// SPDX-License-Identifier: MIT

mod apps;
mod cursor;
mod fonts;
mod scoped;
pub use cursor::CursorChange;
pub(super) use cursor::CursorChanges;
use scoped::Scoped;
mod icons;
mod pairs;
pub use icons::IconChange;
pub(super) use icons::IconChanges;
use icons::StoredIcons;

use super::{AppearanceField, AppearanceLock, Design, SavedAppearance, invalid};
use crate::typography::FontPair;
use crate::{
    Theme,
    applications::{AppChoice, AppChoices, AppDesign, Application},
    personalization::{Accent, Accents},
    style::{StyleEdits, StyleField, StyleSettings},
    validate_slug,
};
pub use fonts::FontChange;
pub(super) use fonts::FontChanges;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, io,
};

const LIMIT: usize = 128;

/// The origin and ID shared by a design's personal adjustments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesignKey(String);

impl DesignKey {
    fn new(id: &str, personal: bool) -> Self {
        let origin = if personal { "personal" } else { "installed" };
        Self(format!("{origin}:{id}"))
    }

    pub fn selected(saved: &SavedAppearance, inspected: Option<&Theme>) -> Self {
        inspected.map_or_else(|| Self::from(saved), Self::from)
    }
}

impl From<&Theme> for DesignKey {
    fn from(theme: &Theme) -> Self {
        Self::new(&theme.id, !theme.builtin)
    }
}

impl From<&SavedAppearance> for DesignKey {
    fn from(saved: &SavedAppearance) -> Self {
        Self::new(saved.theme_id(), saved.personal_theme())
    }
}

fn valid(key: &str) -> bool {
    matches!(key.split_once(':'), Some(("personal" | "installed", id)) if validate_slug(id).is_ok())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AppSelection {
    pub(super) choice: AppChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) palette: Option<Design>,
}

pub(super) type AppSelections = BTreeMap<Application, AppSelection>;

/// The person's choices, independent of the palette and files supplied by the author.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Personalization {
    #[serde(default, skip_serializing_if = "AppSelections::is_empty")]
    pub(super) apps: AppSelections,
    #[serde(default, skip_serializing_if = "StyleSettings::is_default")]
    pub visuals: StyleSettings,
    #[serde(default, skip_serializing_if = "Scoped::is_empty")]
    fonts: Scoped<FontPair>,
    #[serde(default, skip_serializing_if = "Scoped::is_empty")]
    cursors: Scoped<crate::cursor::Choices>,
    #[serde(default, skip_serializing_if = "StoredIcons::is_empty")]
    icons: StoredIcons,
    pub locked_accent: Option<Accent>,
    accents: BTreeMap<String, Accent>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LockSource(Option<DesignKey>);

impl LockSource {
    fn track<T>(&mut self, key: &DesignKey, locked: Option<T>, request: Option<bool>, edited: bool) {
        match request {
            Some(true) if locked.is_none() || edited => self.0 = Some(key.clone()),
            Some(false) => self.0 = None,
            _ => {}
        }
    }

    fn release_if_unchanged<T: Eq>(&mut self, reviewed: T, draft: T) {
        if reviewed == draft {
            self.0 = None;
        }
    }

    fn scope(&self) -> Option<&str> {
        self.0.as_ref().map(|key| key.0.as_str())
    }
}

/// A draft follows other writers on untouched fields and keeps the reviewed values of edited fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalizationDraft {
    reviewed: Personalization,
    retained: AccentChanges,
    retained_apps: BTreeSet<Application>,
    reviewed_apps: BTreeSet<Application>,
    retained_style: StyleEdits,
    retained_fonts: FontChanges,
    retained_cursors: CursorChanges,
    retained_icons: IconChanges,
    interface_source: LockSource,
    monospace_source: LockSource,
    family_source: LockSource,
    size_source: LockSource,
    treatment_source: LockSource,
    folder_source: LockSource,
    pub values: Personalization,
}

impl PersonalizationDraft {
    /// Keep the reviewed edition with a selection so a catalog refresh cannot silently replace it.
    pub fn select_app(&mut self, app: Application, choice: AppChoice, design: Option<&Theme>) {
        self.reviewed_apps.insert(app);
        self.values.set_selection(
            app,
            AppSelection {
                choice,
                palette: design.map(Design::from),
            },
        );
    }

    pub fn apply_apps(&mut self, edits: &AppChoices) {
        for (&app, choice) in edits {
            self.reviewed_apps.remove(&app);
            self.values.set_selection(
                app,
                AppSelection {
                    choice: choice.clone(),
                    palette: None,
                },
            );
            self.retained_apps.insert(app);
        }
    }

    pub fn edited_apps(&self) -> impl Iterator<Item = Application> + '_ {
        Application::ALL.into_iter().filter(|&app| {
            self.retained_apps.contains(&app) || self.reviewed.apps.get(&app) != self.values.apps.get(&app)
        })
    }

    fn app_conflicts<'a>(
        &'a self,
        latest: &'a Personalization,
        reset: bool,
    ) -> impl Iterator<Item = AppearanceField> + 'a {
        self.edited_apps()
            .filter(move |&app| reset || !self.reviewed.same_app(app, latest))
            .map(AppearanceField::App)
    }

    fn follow_apps(&mut self, latest: &Personalization) {
        let edited: BTreeSet<_> = self.edited_apps().collect();
        self.retained_apps.clear();
        self.reviewed_apps.retain(|app| edited.contains(app));
        for app in Application::ALL {
            if !edited.contains(&app) {
                let value = latest.apps.get(&app).cloned().unwrap_or_default();
                self.reviewed.set_selection(app, value.clone());
                self.values.set_selection(app, value);
            } else if !self.reviewed.same_app(app, latest) {
                self.retained_apps.insert(app);
            }
        }
    }

    pub fn apply_style(&mut self, edits: StyleEdits) {
        edits.apply(&mut self.values.visuals);
        self.retained_style = edits.with_defaults(self.retained_style);
    }

    pub fn only_apps(&self) -> bool {
        self.edited_apps().next().is_some()
            && !self.edits_accents()
            && self.visual_edits().is_empty()
            && self.font_edits().is_empty()
            && self.icon_edits().is_empty()
            && self.cursor_edits().is_empty()
    }

    pub fn edits_accents(&self) -> bool {
        !self.edits().is_empty()
    }

    /// Keep explicit action inputs in the next save even when their values match the reviewed choice.
    pub fn include_requested_accents(&mut self, theme: Option<&Theme>, lock: bool) {
        if let Some(theme) = theme {
            let id = DesignKey::from(theme).0;
            let value = self.values.accents.get(&id).copied();
            self.retained.themes.insert(id, value);
        }
        if lock {
            self.retained.lock = Some(Lock {
                accent: self.values.locked_accent,
            });
        }
    }

    pub fn changed(&self) -> bool {
        self.reviewed != self.values
            || !self.retained.is_empty()
            || !self.retained_apps.is_empty()
            || !self.retained_style.is_empty()
            || !self.retained_fonts.is_empty()
            || !self.retained_cursors.is_empty()
            || !self.retained_icons.is_empty()
    }

    fn visual_edits(&self) -> StyleEdits {
        StyleEdits::between(self.reviewed.visuals, self.values.visuals).with_defaults(self.retained_style)
    }

    fn visual_conflicts(&self, latest: &Personalization) -> Vec<StyleField> {
        self.visual_edits()
            .exclude_overlaps(StyleEdits::between(self.reviewed.visuals, latest.visuals))
    }

    pub fn conflicting_fields(&self, base: &SavedAppearance, latest: &SavedAppearance) -> Vec<AppearanceField> {
        let reset = base.last_reset() != latest.last_reset();
        let mut fields = Vec::new();
        let mut edits = self.edits();
        let mut fonts = self.font_checks();
        let mut cursors = self.cursor_checks();
        if !reset {
            fonts.retain_shared(&FontChanges::between(&self.reviewed, latest.personalization()));
            cursors.retain_shared(&CursorChanges::between(&self.reviewed, latest.personalization()));
        }
        fields.extend(self.app_conflicts(latest.personalization(), reset));
        fields.extend(fonts.fields());
        fields.extend(cursors.fields());
        fields.extend(self.overlapping_icons(latest.personalization(), reset).fields());
        if (reset && !edits.is_empty())
            || edits.exclude_overlaps(&AccentChanges::between(&self.reviewed, latest.personalization()))
        {
            fields.push(AppearanceField::Accent);
        }
        if reset {
            fields.extend(self.visual_edits().fields().map(AppearanceField::Visual));
        } else {
            fields.extend(
                self.visual_conflicts(latest.personalization())
                    .into_iter()
                    .map(AppearanceField::Visual),
            );
        }
        fields
    }

    fn edits(&self) -> AccentChanges {
        let mut edits = self.retained.clone();
        let choices = AccentChanges::between(&self.reviewed, &self.values);
        edits.lock = choices.lock.or(edits.lock);
        edits.themes.extend(choices.themes);
        edits
    }

    /// Describe overlapping style controls, the accent lock and the inspected or first affected design.
    pub fn conflicts(&self, latest: &SavedAppearance, inspected: Option<&Theme>) -> Vec<String> {
        let edits = self.edits();
        let updates = AccentChanges::between(&self.reviewed, latest.personalization());
        let selected = DesignKey::selected(latest, inspected).0;
        let describe = |name: &str, saved: Option<Accent>, draft: Option<Accent>, empty: &str| {
            let color = |value: Option<Accent>| value.map_or_else(|| empty.to_owned(), |v| v.to_string());
            format!("{name} · Saved {} · Draft {}", color(saved), color(draft))
        };
        let mut labels = self
            .visual_conflicts(latest.personalization())
            .into_iter()
            .map(|field| {
                format!(
                    "{} · Saved {} · Draft {}",
                    field.label(),
                    field.value(latest.personalization().visuals),
                    field.value(self.values.visuals)
                )
            })
            .collect::<Vec<_>>();
        for app in self.edited_apps() {
            let saved = latest.personalization();
            if !self.reviewed.same_app(app, saved) {
                labels.push(format!(
                    "{} · Saved {} · Draft {}",
                    app.label(),
                    saved.app_label(app, &self.values),
                    self.values.app_label(app, saved)
                ));
            }
        }
        labels.extend(self.font_conflicts(latest.personalization(), &selected));
        labels.extend(self.cursor_conflicts(latest.personalization(), &selected));
        labels.extend(self.icon_conflicts(latest.personalization(), &selected));
        if let Some((edited, saved)) = edits.lock.zip(updates.lock) {
            labels.push(describe("Accent lock", saved.accent, edited.accent, "unlocked"));
        }
        let mut label = None;
        let mut count = 0;
        for (design, edited) in &edits.themes {
            let Some(saved) = updates.themes.get(design) else {
                continue;
            };
            count += 1;
            if label.is_some() && design != &selected {
                continue;
            }
            let Some((origin, id)) = design.split_once(':') else {
                continue;
            };
            let scope = if origin == "personal" {
                "Personal accent"
            } else {
                "Accent"
            };
            label = Some(describe(&format!("{scope} for {id}"), *saved, *edited, "inherited"));
        }
        if let Some(label) = label {
            labels.push(if count > 1 {
                format!("{label} · {} more", count - 1)
            } else {
                label
            });
        }
        labels
    }

    pub fn follow(&mut self, latest: &Personalization) {
        self.follow_apps(latest);
        self.follow_fonts(latest);
        self.follow_cursors(latest);
        self.follow_icons(latest);
        let mut visuals = StyleEdits::between(self.reviewed.visuals, latest.visuals);
        visuals.exclude_overlaps(self.visual_edits());
        visuals.apply(&mut self.reviewed.visuals);
        visuals.apply(&mut self.values.visuals);
        self.retained_style = StyleEdits::between(latest.visuals, self.reviewed.visuals);
        let mut updates = AccentChanges::between(&self.reviewed, latest);
        updates.exclude_overlaps(&self.edits());
        updates.apply(&mut self.reviewed);
        updates.apply(&mut self.values);
        self.retained = AccentChanges::between(latest, &self.reviewed);
    }
}

impl Personalization {
    pub fn same_app(&self, app: Application, other: &Self) -> bool {
        self.apps.get(&app) == other.apps.get(&app)
    }

    /// Whether the catalog still offers the edition this program uses.
    pub fn app_matches(&self, app: Application, design: AppDesign<'_>) -> bool {
        let palette = self.apps.get(&app).and_then(|value| value.palette.as_ref());
        match design {
            AppDesign::Selected(theme) => palette.is_some_and(|saved| saved.matches_theme(theme)),
            AppDesign::Unavailable => false,
            _ => palette.is_none(),
        }
    }

    fn app_label(&self, app: Application, other: &Self) -> String {
        let choice = self.app(app);
        let Some(palette) = self.apps.get(&app).and_then(|selection| selection.palette.as_ref()) else {
            return choice.to_string();
        };
        if choice == other.app(app)
            && let Some(peer) = other.apps.get(&app).and_then(|selection| selection.palette.as_ref())
        {
            if palette.appearance != peer.appearance {
                return format!("{choice} · {} · {}", palette.theme_name, palette.appearance.label());
            }
            if let Some(change) = crate::editing::differences(&palette.colors, &peer.colors).next() {
                return format!(
                    "{choice} · {} · {} #{:06x}",
                    palette.theme_name,
                    change.role.label(),
                    change.a
                );
            }
        }
        format!("{choice} · {} · #{:06x}", palette.theme_name, palette.colors.accent)
    }

    /// The author colors saved with an explicit app selection, without catalog paths or artwork.
    pub fn app_palette(&self, app: Application) -> Option<Theme> {
        let palette = self.apps.get(&app)?.palette.as_ref()?;
        Some(Theme {
            schema_version: crate::SCHEMA_VERSION,
            id: palette.theme_id.clone(),
            name: palette.theme_name.clone(),
            author: String::new(),
            credits: None,
            appearance: palette.appearance,
            colors: palette.colors.clone(),
            backgrounds: vec![],
            root_dir: None,
            builtin: !palette.personal_theme,
        })
    }

    pub fn app(&self, app: Application) -> &AppChoice {
        self.apps
            .get(&app)
            .map_or(&AppChoice::FollowDesktop, |value| &value.choice)
    }

    pub fn set_app(&mut self, app: Application, choice: AppChoice) {
        if self.app(app) != &choice {
            self.set_selection(app, AppSelection { choice, palette: None });
        }
    }

    pub(super) fn set_selection(&mut self, app: Application, selection: AppSelection) {
        if selection.choice == AppChoice::FollowDesktop {
            self.apps.remove(&app);
        } else {
            self.apps.insert(app, selection);
        }
    }

    pub(super) fn app_edits_from(&self, prior: &Self) -> AppSelections {
        Application::ALL
            .into_iter()
            .filter(|app| self.apps.get(app) != prior.apps.get(app))
            .map(|app| (app, self.apps.get(&app).cloned().unwrap_or_default()))
            .collect()
    }

    pub(super) fn validate_apps(apps: &AppSelections) -> io::Result<()> {
        if apps
            .get(&Application::Editor)
            .is_some_and(|v| v.choice == AppChoice::LeaveUnchanged)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Editor has no separate configuration. Choose Follow desktop or a palette.",
            ));
        }
        for AppSelection { choice, palette } in apps.values() {
            if let Some(design) = palette {
                design.validate()?;
                let valid = match choice {
                    AppChoice::Specific { id, personal } => {
                        *id == design.theme_id && *personal == design.personal_theme
                    }
                    AppChoice::AlwaysDark => design.appearance.is_dark(),
                    AppChoice::AlwaysLight => !design.appearance.is_dark(),
                    _ => false,
                };
                if !valid {
                    return Err(invalid("Saved app palette does not match the choice."));
                }
            }
            if let AppChoice::Specific { id, .. } = choice
                && crate::validate_slug(id).is_err()
            {
                return Err(invalid("Invalid app theme ID."));
            }
        }
        Ok(())
    }

    pub(super) fn keep_opt_outs(&mut self, prior: &Self) {
        for (&app, selection) in &prior.apps {
            if selection.choice == AppChoice::LeaveUnchanged {
                self.set_app(app, AppChoice::LeaveUnchanged);
            }
        }
    }

    pub fn draft(&self) -> PersonalizationDraft {
        PersonalizationDraft {
            reviewed: self.clone(),
            retained: AccentChanges::default(),
            retained_apps: Default::default(),
            reviewed_apps: Default::default(),
            retained_style: StyleEdits::default(),
            retained_fonts: FontChanges::default(),
            retained_cursors: CursorChanges::default(),
            retained_icons: IconChanges::default(),
            interface_source: LockSource::default(),
            monospace_source: LockSource::default(),
            family_source: LockSource::default(),
            size_source: LockSource::default(),
            treatment_source: LockSource::default(),
            folder_source: LockSource::default(),
            values: self.clone(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.apps.is_empty()
            && self.visuals.is_default()
            && self.icons.is_empty()
            && self.fonts.is_empty()
            && self.cursors.is_empty()
            && self.locked_accent.is_none()
            && self.accents.is_empty()
    }

    pub(super) fn check_capacity(&self) -> io::Result<()> {
        if self.accents.len() > LIMIT || !self.icons.in_bounds() || !self.fonts.in_bounds() || !self.cursors.in_bounds()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Clear an adjustment before customizing another theme.",
            ));
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if !self.fonts.valid() {
            return Err(invalid("Invalid saved font choices."));
        }
        if !self.cursors.valid() {
            return Err(invalid("Invalid saved cursor choices."));
        }
        Self::validate_apps(&self.apps)?;
        if self.apps.values().any(|value| value.choice == AppChoice::FollowDesktop) {
            return Err(invalid("Redundant app theme choice."));
        }
        self.icons.validate()?;
        if self.accents.len() > LIMIT || !self.accents.keys().all(|name| valid(name)) {
            return Err(invalid("Invalid saved theme adjustments."));
        }
        Ok(())
    }

    pub fn accents(&self, design: impl Into<DesignKey>) -> Accents {
        Accents {
            locked: self.locked_accent,
            adjustment: self.accents.get(&design.into().0).copied(),
        }
    }

    pub fn set_accent(&mut self, design: impl Into<DesignKey>, accent: Option<Accent>) {
        self.adjust(design.into().0, accent);
    }

    fn adjust(&mut self, key: String, value: Option<Accent>) {
        if let Some(value) = value {
            self.accents.insert(key, value);
        } else {
            self.accents.remove(&key);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    accent: Option<Accent>,
}

/// The local adjustment or cross-theme lock affected by a history operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase")]
pub enum AccentChange {
    Lock {
        before: Option<Accent>,
        after: Option<Accent>,
    },
    Theme {
        theme_id: String,
        personal_theme: bool,
        before: Option<Accent>,
        after: Option<Accent>,
    },
}

impl fmt::Display for AccentChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (from, to, absent) = match self {
            Self::Lock { before, after } => {
                f.write_str("Accent lock")?;
                (before, after, "unlocked")
            }
            Self::Theme {
                theme_id,
                personal_theme,
                before,
                after,
            } => {
                let origin = if *personal_theme { "personal" } else { "installed" };
                write!(f, "Accent for {origin} {theme_id}")?;
                (before, after, "inherited")
            }
        };
        let color = |value: &Option<Accent>| value.map_or_else(|| absent.to_owned(), |c| c.to_string());
        write!(f, " · {} → {}", color(from), color(to))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccentChanges {
    lock: Option<Lock>,
    themes: BTreeMap<String, Option<Accent>>,
}

impl AccentChanges {
    pub(super) fn describe(&self, from: &Personalization) -> Vec<AccentChange> {
        let lock = self.lock.iter().map(|change| AccentChange::Lock {
            before: from.locked_accent,
            after: change.accent,
        });
        let themes = self.themes.iter().filter_map(|(key, after)| {
            let (origin, id) = key.split_once(':')?;
            Some(AccentChange::Theme {
                theme_id: id.to_owned(),
                personal_theme: origin == "personal",
                before: from.accents.get(key).copied(),
                after: *after,
            })
        });
        lock.chain(themes).collect()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.lock.is_none() && self.themes.is_empty()
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if self.themes.len() > LIMIT * 2 || !self.themes.keys().all(|name| valid(name)) {
            return Err(invalid("Invalid previous theme adjustments."));
        }
        Ok(())
    }

    pub(super) fn between(from: &Personalization, to: &Personalization) -> Self {
        let lock = (from.locked_accent != to.locked_accent).then_some(Lock {
            accent: to.locked_accent,
        });
        let themes = from
            .accents
            .keys()
            .chain(to.accents.keys())
            .filter(|id| from.accents.get(*id) != to.accents.get(*id))
            .map(|id| (id.clone(), to.accents.get(id).copied()))
            .collect();
        Self { lock, themes }
    }

    pub(super) fn apply(&self, target: &mut Personalization) {
        if let Some(lock) = &self.lock {
            target.locked_accent = lock.accent;
        }
        for (id, value) in &self.themes {
            target.adjust(id.clone(), *value);
        }
    }

    pub(super) fn exclude_overlaps(&mut self, other: &Self) -> bool {
        let shared_lock = other.lock.is_some() && self.lock.take().is_some();
        let original = self.themes.len();
        self.themes.retain(|id, _| !other.themes.contains_key(id));
        shared_lock || self.themes.len() != original
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AppRequest {
    Resolve,
    Reviewed,
}

pub(super) struct StagedPersonalization {
    pub(super) values: Personalization,
    pub(super) requested: BTreeMap<Application, AppRequest>,
}

impl AppearanceLock {
    /// Merge the reviewed adjustments into the next commit attempt under the writer lock.
    pub fn stage_personalization(&mut self, base: &SavedAppearance, draft: &PersonalizationDraft) -> io::Result<()> {
        self.staged = None;
        if base.last_reset() != self.current.last_reset() || !draft.conflicting_fields(base, &self.current).is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The appearance changed. Review it before saving.",
            ));
        }
        let mut next = self.current.personalization.clone();
        let mut requested = BTreeMap::new();
        for app in draft.edited_apps() {
            next.set_selection(app, draft.values.apps.get(&app).cloned().unwrap_or_default());
            let request = if draft.reviewed_apps.contains(&app) {
                AppRequest::Reviewed
            } else {
                AppRequest::Resolve
            };
            requested.insert(app, request);
        }
        draft.font_edits().apply(&mut next);
        draft.cursor_edits().apply(&mut next);
        draft.icon_edits().apply(&mut next);
        draft.edits().apply(&mut next);
        draft.visual_edits().apply(&mut next.visuals);
        next.check_capacity()?;
        next.validate()?;
        self.staged = Some(StagedPersonalization {
            values: next,
            requested,
        });
        Ok(())
    }
}
