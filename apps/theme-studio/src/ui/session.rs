// SPDX-License-Identifier: MIT

use super::fetch::Fetch;
use crowbar_actions::{
    ActionError,
    appearance::library::{ImportReport, Imported, OnDesktop, Picture, RemotePictures, WorkingTheme},
};
use crowbar_theme::{
    accessibility::readable,
    editing::{Measurement, Role, measurements},
    store::SavedAppearance,
};
use crowbar_ui::DraftGuard;
use gpui::{RenderImage, Window};
use std::{cell::OnceCell, sync::Arc};

const STEPS: usize = 128;

pub(super) type Tiles = Vec<Arc<RenderImage>>;

pub(super) type Read = Result<(Vec<Picture>, usize), ActionError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Burst {
    Name,
    Typed(Option<Role>),
    Held(Option<Role>),
    Drag,
}

#[derive(Clone)]
struct Step {
    theme: WorkingTheme,
    tiles: Tiles,
}

pub(super) struct Failing {
    pub(super) worst: Measurement,
    pub(super) count: usize,
    pub(super) unreadable: bool,
}

pub(super) struct Download {
    pub(super) pictures: Arc<RemotePictures>,
    pub(super) fetch: Fetch,
    pub(super) read: Option<Read>,
}

pub(super) struct Session {
    pub(super) number: u32,
    pub(super) theme: WorkingTheme,
    pub(super) tiles: Tiles,
    pub(super) report: Option<ImportReport>,
    pub(super) download: Option<Download>,
    pub(super) loading: bool,
    untouched: bool,
    saved: Step,
    undo: Vec<Step>,
    redo: Vec<Step>,
    parked: Vec<Step>,
    burst: Option<Burst>,
    guard: DraftGuard,
    failing: OnceCell<Option<Failing>>,
}

fn tiles(theme: &WorkingTheme, known: Option<&Step>) -> Result<Tiles, ActionError> {
    let drawn = |digest: [u8; 32]| {
        let known = known?;
        let same = |item: &Picture| item.preview().digest == digest;
        known.tiles.get(known.theme.pictures().iter().position(same)?).cloned()
    };
    theme
        .pictures()
        .iter()
        .map(|item| {
            let picture = item.preview();
            drawn(picture.digest)
                .or_else(|| crowbar_ui::render_wallpaper(picture.width, picture.height, picture.rgba.clone()))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| ActionError::internal("Could not show this picture."))
}

impl Session {
    pub(super) fn prepare(theme: WorkingTheme) -> Result<Self, ActionError> {
        let tiles = tiles(&theme, None)?;
        Ok(Self::with(theme, tiles))
    }

    fn with(theme: WorkingTheme, tiles: Tiles) -> Self {
        let saved = Step {
            theme: theme.clone(),
            tiles: tiles.clone(),
        };
        let mut guard = DraftGuard::default();
        if theme.id().is_none() {
            guard.changed();
        }
        Self {
            number: 0,
            theme,
            tiles,
            report: None,
            download: None,
            loading: false,
            untouched: false,
            saved,
            undo: Vec::new(),
            redo: Vec::new(),
            parked: Vec::new(),
            burst: None,
            guard,
            failing: OnceCell::new(),
        }
    }

    pub(super) fn blank() -> Self {
        Self {
            untouched: true,
            ..Self::with(WorkingTheme::blank(), Tiles::new())
        }
    }

    pub(super) fn colors_only(theme: WorkingTheme) -> Self {
        Self {
            loading: true,
            ..Self::with(theme, Tiles::new())
        }
    }

    pub(super) fn imported(imported: Imported) -> Result<Self, ActionError> {
        Ok(Self {
            report: Some(imported.report),
            ..Self::prepare(imported.theme)?
        })
    }

    pub(super) fn from_market(imported: Imported, saved: WorkingTheme) -> Result<Self, ActionError> {
        Ok(Self {
            report: Some(imported.report),
            ..Self::prepare(saved)?
        })
    }

    pub(super) fn keep_download(&mut self, earlier: &mut Self) {
        let same = self.theme.id() == earlier.theme.id();
        let left = self.theme.left().filter(|_| same);
        let wanted = |download: &mut Download| left.is_some_and(|left| left.same_as(&download.pictures));
        self.download = earlier.download.take_if(wanted);
    }

    pub(super) fn dirty(&self) -> bool {
        self.guard.is_dirty()
    }

    pub(super) fn holds_work(&self) -> bool {
        self.dirty() && !self.untouched
    }

    pub(super) fn holds_steps(&self) -> bool {
        self.holds_work() || self.can_step(false)
    }

    pub(super) fn is_applied(&self, desktop: &OnDesktop) -> bool {
        if self.loading {
            self.theme.version().is_some_and(|version| desktop.has(&version))
        } else {
            desktop.shows(&self.theme)
        }
    }

    pub(super) fn is_new(&self) -> bool {
        self.theme.id().is_none()
    }

    pub(super) fn revision(&self) -> u64 {
        self.guard.revision()
    }

    pub(super) fn title(&self) -> String {
        let name = self.theme.name.trim();
        if name.is_empty() { "Untitled" } else { name }.to_owned()
    }

    pub(super) fn selected_tile(&self) -> Option<Arc<RenderImage>> {
        self.tiles.get(self.theme.selected()?).cloned()
    }

    fn settle(&mut self) {
        self.guard.changed();
        if self.theme.unchanged() {
            self.guard.saved(self.guard.revision());
        }
        self.untouched = false;
        self.failing = OnceCell::new();
    }

    fn steps_mut(&mut self) -> impl Iterator<Item = &mut Step> {
        self.undo.iter_mut().chain(&mut self.redo).chain(&mut self.parked)
    }

    pub(super) fn follow_wallpaper(&mut self, desktop: &SavedAppearance) {
        if self.loading {
            return;
        }
        self.steps_mut().for_each(|step| step.theme.follow_wallpaper(desktop));
        self.saved.theme.follow_wallpaper(desktop);
        self.theme.follow_wallpaper(desktop);
        for steps in [&mut self.undo, &mut self.redo] {
            steps.dedup_by(|step, earlier| step.theme.same_as(&earlier.theme));
            steps.pop_if(|step| step.theme.same_as(&self.theme));
        }
        if self.dirty() == self.theme.unchanged() {
            self.settle();
        }
    }

    pub(super) fn keep_wallpaper(&mut self, earlier: &Self) {
        if self.theme.id() != earlier.theme.id() || !earlier.theme.chose_wallpaper() {
            return;
        }
        let digest = |theme: &WorkingTheme, index: usize| theme.pictures()[index].preview().digest;
        let chosen = earlier.theme.selected().map(|index| digest(&earlier.theme, index));
        let listed = (0..self.theme.pictures().len()).find(|&index| Some(digest(&self.theme, index)) == chosen);
        if let Some(index) = listed {
            self.edit(None, |theme| theme.select(index).unwrap_or_default());
        }
    }

    fn step(&self) -> Step {
        Step {
            theme: self.theme.clone(),
            tiles: self.tiles.clone(),
        }
    }

    pub(super) fn edit(&mut self, burst: Option<Burst>, change: impl FnOnce(&mut WorkingTheme)) -> bool {
        let before = self.step();
        change(&mut self.theme);
        self.record(before, burst)
    }

    pub(super) fn show(&mut self, theme: WorkingTheme) -> Result<bool, ActionError> {
        let before = self.step();
        self.tiles = tiles(&theme, Some(&before))?;
        self.theme = theme;
        Ok(self.record(before, None))
    }

    pub(super) fn remove_picture(&mut self, index: usize, desktop: Option<&SavedAppearance>) -> bool {
        let before = self.step();
        if self.theme.remove(index).is_err() {
            return false;
        }
        if let Some(desktop) = desktop {
            self.theme.follow_wallpaper(desktop);
        }
        self.tiles.remove(index);
        self.record(before, None)
    }

    fn record(&mut self, before: Step, burst: Option<Burst>) -> bool {
        if before.theme.same_as(&self.theme) {
            return false;
        }
        if burst.is_none() || self.burst != burst {
            if self.undo.len() == STEPS {
                self.undo.remove(0);
            }
            self.undo.push(before);
            self.parked = std::mem::take(&mut self.redo);
        }
        self.redo.clear();
        self.burst = burst;
        self.settle();
        true
    }

    pub(super) fn held(&mut self, target: Option<Role>, repeated: bool) -> Burst {
        if self.burst == Some(Burst::Drag) {
            return Burst::Drag;
        }
        if !repeated {
            self.burst = None;
        }
        Burst::Held(target)
    }

    pub(super) fn end_burst(&mut self) {
        self.burst = None;
    }

    pub(super) fn cancel_drag(&mut self) {
        if self.burst == Some(Burst::Drag) {
            self.step_back(true);
            self.redo = std::mem::take(&mut self.parked);
        }
    }

    pub(super) fn can_step(&self, back: bool) -> bool {
        !if back { &self.undo } else { &self.redo }.is_empty()
    }

    #[cfg(test)]
    pub(super) fn steps(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    #[cfg(test)]
    pub(super) fn trail(&self) -> [Vec<WorkingTheme>; 2] {
        [&self.undo, &self.redo].map(|steps| steps.iter().map(|step| step.theme.clone()).collect())
    }

    pub(super) fn step_back(&mut self, back: bool) -> bool {
        let now = self.step();
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(step) = from.pop() else { return false };
        to.push(now);
        self.put(step);
        true
    }

    fn put(&mut self, step: Step) {
        self.theme = self.theme.returned_to(&step.theme);
        self.tiles = step.tiles;
        self.burst = None;
        self.settle();
    }

    pub(super) fn revert(&mut self) {
        let before = self.step();
        self.put(self.saved.clone());
        self.record(before, None);
        self.burst = None;
    }

    pub(super) fn become_copy(&mut self, number: u32) {
        self.theme = self.theme.duplicate();
        self.number = number;
        self.saved = self.step();
        self.rebase();
    }

    pub(super) fn finish_save(&mut self, theme: WorkingTheme, revision: u64) -> Result<(), ActionError> {
        let tiles = tiles(&theme, Some(&self.step()))?;
        self.saved = Step {
            theme: theme.clone(),
            tiles: tiles.clone(),
        };
        if self.guard.revision() == revision {
            self.theme.clone_from(&theme);
            self.tiles = tiles;
        } else {
            self.theme = theme.returned_to(&self.theme);
        }
        self.rebase();
        Ok(())
    }

    fn rebase(&mut self) {
        let base = self.saved.theme.clone();
        self.steps_mut()
            .for_each(|step| step.theme = base.returned_to(&step.theme));
        self.burst = None;
        self.settle();
    }

    pub(super) fn failing(&self) -> Option<&Failing> {
        self.failing
            .get_or_init(|| {
                let colors = self.theme.colors();
                let mut failing: Vec<_> = measurements(&colors)
                    .into_iter()
                    .filter(|pair| !pair.contrast.passes())
                    .collect();
                let score = |pair: &Measurement| pair.contrast.ratio() / pair.contrast.minimum;
                failing.sort_by(|a, b| score(a).total_cmp(&score(b)));
                Some(Failing {
                    worst: *failing.first()?,
                    count: failing.len(),
                    unreadable: readable(&colors).is_none(),
                })
            })
            .as_ref()
    }

    pub(super) fn release(self, w: &mut Window) {
        let steps = [self.undo, self.redo, self.parked, vec![self.saved]]
            .into_iter()
            .flatten();
        for tile in steps.flat_map(|step| step.tiles).chain(self.tiles) {
            let _ = w.drop_image(tile);
        }
    }
}
