// SPDX-License-Identifier: MIT
//! Whatever the window shows after a person's last act is what the desktop becomes.

use super::*;
use crate::pages::appearance::state::{look::Look, queue::ChosenWallpaper};
use crowbar_actions::appearance::Wallpaper;
use crowbar_theme::{
    cursor::CursorEdits, icons::IconEdits, store::SavedAppearance, style::StyleEdits, typography::FontEdits,
};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
enum Act {
    Theme(usize),
    Background(usize),
    Stale(usize, usize),
    Follow,
    Open,
    Opened(bool),
    Prefer(PreferenceEdits),
    Undo,
    Draw,
    Close,
    Reset,
    Write,
    Refuse,
    Observe,
    Elsewhere(Other),
}

#[derive(Clone, Debug)]
enum Other {
    Theme(usize),
    Next,
    Own,
    Prefer(PreferenceEdits),
    Undo,
    Damage,
}

fn preference() -> impl Strategy<Value = PreferenceEdits> {
    fn one<T: Copy + std::fmt::Debug + 'static>(
        values: &[T],
        put: impl Fn(&mut PreferenceEdits, Option<T>) + 'static,
    ) -> BoxedStrategy<PreferenceEdits> {
        proptest::sample::select(values.to_vec())
            .prop_map(move |value| {
                let mut edits = PreferenceEdits::default();
                put(&mut edits, Some(value));
                edits
            })
            .boxed()
    }
    let fonts = ["Manrope", "IBM Plex Mono", "Geist"].map(|name| FontName::new(name).unwrap());
    let tela = AppIcons::Pack(PackName::new("crowbaros-tela").unwrap());
    let sizes = [11, 13, 16, 20].map(|size| TextSize::new(size).unwrap());
    proptest::strategy::Union::new([
        one(&[Style::Crowbar, Style::Sharp, Style::Soft], |e, v| {
            e.visuals = StyleEdits {
                style: v,
                ..Default::default()
            }
        }),
        one(&[Density::Compact, Density::Comfortable], |e, v| {
            e.visuals = StyleEdits {
                density: v,
                ..Default::default()
            }
        }),
        one(&[Corners::Inherit, Corners::Square], |e, v| {
            e.visuals = StyleEdits {
                corners: v,
                ..Default::default()
            }
        }),
        one(&[Border::Inherit, Border::Bold], |e, v| {
            e.visuals = StyleEdits {
                frame_border: v,
                ..Default::default()
            }
        }),
        one(&[Size::Inherit, Size::Large], |e, v| {
            e.visuals = StyleEdits {
                bar_and_dock: v,
                ..Default::default()
            }
        }),
        one(&fonts, |e, v| {
            e.typography = FontEdits {
                interface: v,
                ..Default::default()
            }
        }),
        one(&fonts, |e, v| {
            e.typography = FontEdits {
                monospace: v,
                ..Default::default()
            }
        }),
        one(&sizes, |e, v| e.text_size = v),
        one(&[Treatment::Outline, Treatment::Duotone], |e, v| {
            e.icons = IconEdits {
                treatment: v,
                ..Default::default()
            }
        }),
        one(&[FolderColor::Accent, FolderColor::Gold], |e, v| {
            e.icons = IconEdits {
                folder: v,
                ..Default::default()
            }
        }),
        one(&[AppIcons::Own, tela], |e, v| {
            e.icons = IconEdits {
                apps: v,
                ..Default::default()
            }
        }),
        one(&[Treatment::Outline, Treatment::Solid], |e, v| {
            e.cursor = CursorEdits {
                family: v,
                ..Default::default()
            }
        }),
        one(&[cursor::Size::ALL[0], cursor::Size::ALL[4]], |e, v| {
            e.cursor = CursorEdits {
                size: v,
                ..Default::default()
            }
        }),
        one(&[true, false], |e, v| e.reduced_motion = v),
    ])
}

type Fields = BTreeMap<String, serde_json::Value>;

fn fields(preferences: AppearancePreferences) -> Fields {
    let serde_json::Value::Object(groups) = serde_json::to_value(preferences).unwrap() else {
        unreachable!()
    };
    let fields = groups.into_iter().flat_map(|(group, value)| match value {
        serde_json::Value::Object(fields) => fields
            .into_iter()
            .map(|(name, value)| (format!("{group}.{name}"), value))
            .collect(),
        value => vec![(group, value)],
    });
    fields.collect()
}

fn merged(settled: &Fields, shown: &Fields, base: &Fields) -> Fields {
    let chosen = shown.iter().filter(|(name, value)| settled[*name] != **value);
    let mut merged = base.clone();
    merged.extend(chosen.map(|(name, value)| (name.clone(), value.clone())));
    merged
}

fn quiet_act() -> impl Strategy<Value = Act> {
    prop_oneof![
        5 => (0_usize..THEMES.len()).prop_map(Act::Theme),
        4 => (0_usize..3).prop_map(Act::Background),
        1 => Just(Act::Follow),
        2 => Just(Act::Open),
        2 => Just(Act::Opened(true)),
        5 => preference().prop_map(Act::Prefer),
        5 => Just(Act::Undo),
        1 => Just(Act::Close),
        6 => Just(Act::Write),
        1 => Just(Act::Observe),
    ]
}

fn any_act() -> impl Strategy<Value = Act> {
    let other = prop_oneof![
        4 => (0_usize..THEMES.len()).prop_map(Other::Theme),
        3 => Just(Other::Next),
        2 => Just(Other::Own),
        3 => preference().prop_map(Other::Prefer),
        2 => Just(Other::Undo),
        1 => Just(Other::Damage),
    ];
    prop_oneof![
        24 => quiet_act(),
        1 => Just(Act::Opened(false)),
        1 => (0_usize..THEMES.len(), 0_usize..3).prop_map(|(theme, index)| Act::Stale(theme, index)),
        1 => Just(Act::Draw),
        1 => Just(Act::Close),
        2 => Just(Act::Refuse),
        4 => other.prop_map(Act::Elsewhere),
        4 => Just(Act::Observe),
        1 => Just(Act::Reset),
    ]
}

const THEMES: [&str; 5] = ["nullkeel-dark", "nullkeel-light", "nord", "harbor", "zenith"];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Desk {
    theme: String,
    background: Option<String>,
    builtin: Wallpaper,
    own: Option<String>,
    preferences: AppearancePreferences,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Backdrop {
    Own(String),
    Theme(String),
    Builtin(Wallpaper),
}

type Face = (String, Backdrop, Fields);

impl Desk {
    fn of(saved: &SavedAppearance, own: &BTreeMap<String, String>) -> Self {
        let pinned = saved.wallpaper_info().filter(|_| saved.wallpaper_pinned());
        Self {
            theme: saved.theme_id().to_owned(),
            background: saved.background().map(str::to_owned),
            builtin: saved.builtin_wallpaper(),
            own: pinned.map(|info| own[&info.revision].clone()),
            preferences: *saved.preferences(),
        }
    }

    fn face(&self) -> Face {
        let backdrop = match (&self.own, &self.background) {
            (Some(own), _) => Backdrop::Own(own.clone()),
            (None, Some(name)) => Backdrop::Theme(name.clone()),
            (None, None) => Backdrop::Builtin(self.builtin),
        };
        (self.theme.clone(), backdrop, fields(self.preferences))
    }
}

struct Model {
    settled: Desk,
    back: Option<Desk>,
    shown: Desk,
    memory: BTreeMap<String, Option<String>>,
    opening: bool,
    outdated: bool,
}

impl Model {
    fn dress(&mut self, theme: &str, background: Option<String>) {
        let shipped = background.as_deref().and_then(Wallpaper::of_background);
        self.shown.theme = theme.to_owned();
        self.shown.builtin = shipped.unwrap_or(self.settled.builtin);
        self.shown.background = background;
    }

    fn dress_as_last_used(&mut self, theme: &str) {
        self.dress(theme, self.memory[theme].clone());
    }

    fn remember(&mut self) {
        let Desk { theme, background, .. } = self.settled.clone();
        self.memory.insert(theme, background);
    }

    fn send(&mut self) {
        if std::mem::take(&mut self.outdated) || self.shown != self.settled {
            self.back = Some(std::mem::replace(&mut self.settled, self.shown.clone()));
            self.remember();
        }
    }

    fn undo(&mut self) {
        if self.opening || self.shown != self.settled {
            self.opening = false;
        } else if let Some(back) = self.back.take() {
            self.back = Some(std::mem::replace(&mut self.settled, back));
            self.remember();
        }
        self.shown = self.settled.clone();
    }
}

struct Window {
    account: Account,
    state: AppearanceState,
    model: Model,
    sent: Option<Step>,
    own: BTreeMap<String, String>,
    pictures: usize,
    opening: u64,
    clicked: BTreeSet<(String, String)>,
    unseen: bool,
    told: bool,
    unread: bool,
    closing: bool,
}

type Checked = Result<(), TestCaseError>;

fn face_of(look: &Look<'_>, own: &BTreeMap<String, String>) -> Face {
    let backdrop = match look.picture {
        Picture::Saved => Desk::of(look.record(), own).face().1,
        Picture::Picked(file) => Backdrop::Own(file.path.file_name().unwrap().to_string_lossy().into_owned()),
        Picture::Theme(name) => Backdrop::Theme(name.to_owned()),
        Picture::Builtin => Backdrop::Builtin(look.builtin),
    };
    (look.theme().to_owned(), backdrop, fields(look.preferences))
}

impl Window {
    fn new(fresh: bool) -> Self {
        let account = Account::new();
        add_harbor(&account.paths);
        let nord = crowbar_theme::builtin::nord();
        account
            .paths
            .theme_store()
            .save_custom_theme("Zenith", nord.colors, nord.appearance, &[])
            .unwrap();
        if !fresh {
            account.apply_theme("nullkeel-dark", "signal-feather.png");
        }
        let state = account.open();
        let desk = Desk::of(state.saved(), &BTreeMap::new());
        let model = Model {
            settled: desk.clone(),
            back: None,
            shown: desk,
            memory: BTreeMap::new(),
            opening: false,
            outdated: false,
        };
        let mut window = Self {
            account,
            state,
            model,
            sent: None,
            own: BTreeMap::new(),
            pictures: 0,
            opening: 0,
            clicked: BTreeSet::new(),
            unseen: false,
            told: false,
            unread: false,
            closing: false,
        };
        window.start_over();
        window
    }

    fn face(&self) -> Face {
        face_of(&self.state.look(), &self.own)
    }

    fn disk(&self) -> Option<SavedAppearance> {
        self.account.paths.theme_store().display_appearance().ok()
    }

    fn start_over(&mut self) {
        let saved = self.state.saved();
        let mut settled = Desk::of(saved, &self.own);
        let mut back = saved.undone().map(|undone| Desk::of(&undone, &self.own));
        let mut memory = BTreeMap::new();
        for id in THEMES {
            let theme = self.state.entry(id).unwrap().theme();
            let name = saved
                .background_for(theme)
                .or(theme.backgrounds.first().map(String::as_str));
            memory.insert(id.to_owned(), name.map(str::to_owned));
        }
        if self.state.queue.undo
            && let Some(undone) = back.take()
        {
            back = Some(std::mem::replace(&mut settled, undone));
        }
        let look = self.state.look();
        let preferences = look.preferences;
        self.model = Model {
            shown: settled.clone(),
            settled,
            back,
            memory,
            opening: self.state.opening_picture(),
            outdated: false,
        };
        self.model.remember();
        let (theme, backdrop, _) = face_of(&look, &self.own);
        if theme != self.model.settled.theme {
            self.model.dress_as_last_used(&theme);
        }
        self.model.shown.own = None;
        match backdrop {
            Backdrop::Own(own) => self.model.shown.own = Some(own),
            Backdrop::Theme(name) => self.model.dress(&theme, Some(name)),
            Backdrop::Builtin(_) => self.model.dress(&theme, None),
        }
        self.model.shown.preferences = preferences;
    }

    fn take_picture(&mut self) -> (PersonalPicture, PictureFile) {
        self.pictures += 1;
        let path = self.account.dir.path().join(format!("own-{}.png", self.pictures));
        let shade = u8::try_from(self.pictures).unwrap();
        image::RgbaImage::from_pixel(2, 1, image::Rgba([shade, 32, 68, 255]))
            .save(&path)
            .unwrap();
        (PersonalPicture::read(&path).unwrap(), PictureFile::read(path))
    }

    fn note_own(&mut self, name: String) {
        let saved = self.disk().unwrap();
        self.own.insert(saved.wallpaper_info().unwrap().revision.clone(), name);
    }

    fn chose(&mut self, taken: bool) -> Checked {
        if taken {
            prop_assert_eq!(&self.state.error, &None);
            self.told = false;
            self.unread = false;
        }
        Ok(())
    }

    fn person(&mut self, act: &Act) -> Checked {
        let shown = self.model.shown.theme.clone();
        let ignores = !self.state.editable();
        match *act {
            Act::Theme(index) => {
                let taken = self.state.choose_theme(THEMES[index]);
                prop_assert!(taken || ignores || shown == THEMES[index]);
                if taken && shown != THEMES[index] {
                    self.model.dress_as_last_used(THEMES[index]);
                }
                self.chose(taken)
            }
            Act::Background(index) => {
                let entry = self.state.entry(&shown).unwrap();
                let Some(name) = entry.theme().backgrounds.get(index).cloned() else {
                    return Ok(());
                };
                let taken = self.state.choose_background(&shown, &name);
                let on_show = self.model.shown.face().1 == Backdrop::Theme(name.clone());
                prop_assert!(taken || ignores || (on_show && !self.model.opening));
                if taken {
                    self.clicked.insert((shown.clone(), name.clone()));
                    self.model.dress(&shown, Some(name));
                    self.model.shown.own = None;
                    self.model.opening = false;
                }
                self.chose(taken)
            }
            Act::Stale(theme, index) => {
                let entry = self.state.entry(THEMES[theme]).unwrap();
                let Some(name) = entry.theme().backgrounds.get(index).cloned() else {
                    return Ok(());
                };
                if shown == THEMES[theme] || ignores {
                    return Ok(());
                }
                prop_assert!(!self.state.choose_background(THEMES[theme], &name));
                self.refused()
            }
            Act::Follow => {
                let taken = self.state.follow_theme(&shown);
                let own = self.model.shown.own.is_some();
                prop_assert!(taken || ignores || !(own || self.model.opening));
                if taken {
                    self.model.dress_as_last_used(&shown);
                    self.model.shown.own = None;
                    self.model.opening = false;
                }
                self.chose(taken)
            }
            Act::Open if self.state.editable() && !self.state.opening_picture() => {
                self.opening = self.state.open_picture();
                self.model.opening = true;
                self.chose(true)
            }
            Act::Prefer(_) if !self.state.editable() => Ok(()),
            Act::Prefer(edits) => {
                self.state.edit(|preferences| edits.apply(preferences));
                edits.apply(&mut self.model.shown.preferences);
                self.chose(true)
            }
            Act::Undo => {
                let model = &self.model;
                let undoes = model.opening || model.shown != model.settled || model.back.is_some();
                let taken = self.state.undo();
                prop_assert!(taken || ignores || !undoes);
                if taken {
                    self.model.undo();
                }
                self.chose(taken)
            }
            Act::Draw => {
                self.state.drawn();
                self.unread = false;
                Ok(())
            }
            Act::Close => {
                let waits = self.state.close_once_saved();
                let left = self.sent.is_some() || self.model.opening;
                let unread = std::mem::take(&mut self.unread);
                prop_assert_eq!(waits, left || unread);
                prop_assert_eq!(self.state.calls_back(), unread);
                self.closing = left && !unread;
                Ok(())
            }
            Act::Reset if self.sent.is_none() => {
                self.sent = self.state.reset();
                if self.sent.is_some() {
                    self.told = false;
                    self.unread = false;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn refused(&mut self) -> Checked {
        prop_assert!(self.state.error.is_some());
        self.told = true;
        prop_assert_eq!(self.state.calls_back(), self.closing);
        self.unread |= !std::mem::take(&mut self.closing);
        Ok(())
    }

    fn opened(&mut self, readable: bool) -> Checked {
        if !self.model.opening {
            return Ok(());
        }
        self.model.opening = false;
        let picked = self.take_picture();
        let name = picked.1.path.file_name().unwrap().to_string_lossy().into_owned();
        if readable {
            self.state.picture_opened(self.opening, Ok(picked));
            let theme = self.model.shown.theme.clone();
            self.model.dress_as_last_used(&theme);
            self.model.shown.own = Some(name);
            return Ok(());
        }
        self.state
            .picture_opened(self.opening, Err(ActionError::invalid_input("This image is damaged.")));
        self.refused()
    }

    fn write(&mut self, allowed: bool) -> Checked {
        let Some(step) = self.sent.take() else { return Ok(()) };
        let before = self.disk();
        let face = self.face();
        let own = self.state.picture_sent().map(|file| file.path.clone());
        let waited = self.wallpaper_waits();
        let next = self.state.queue.choice.clone();
        let chosen = next.wallpaper.is_some();
        let undoing = self.state.queue.undo;
        let seen = self.state.saved().revision();
        let result = if allowed {
            save(&self.account.paths, &step)
        } else {
            Err(ActionError::io("No space left on device."))
        };
        let after = self.disk();
        let unchanged = before == after;
        if result.is_err() {
            prop_assert!(!allowed || self.unseen, "refused with no other program: {step:?}");
            prop_assert_eq!(&before, &after);
            let settled = self.model.settled.clone();
            let shown = self.model.shown.clone();
            let outdated = result.as_ref().is_err_and(|error| error.kind == ErrorKind::Conflict);
            self.state.finish(result);
            self.refused()?;
            if outdated {
                prop_assert_eq!(&self.state.queue.choice.theme, &next.theme);
                prop_assert_eq!(self.state.queue.choice.preferences, next.preferences);
                prop_assert_eq!(&self.state.queue.choice.wallpaper, &None);
            }
            if matches!(step, Step::Reset) {
                return Ok(());
            }
            let now = self.face();
            let base = Desk::of(self.state.saved(), &self.own);
            let theme = if shown.theme == settled.theme {
                &base.theme
            } else {
                &shown.theme
            };
            prop_assert_eq!(&now.0, theme);
            let [settled, shown, base] = [&settled, &shown, &base].map(|desk| fields(desk.preferences));
            prop_assert_eq!(&now.2, &merged(&settled, &shown, &base));
            if matches!(next.wallpaper, Some(ChosenWallpaper::Follow)) {
                prop_assert!(!self.state.pinned() || self.state.error.as_ref().unwrap().contains("wallpaper"));
            } else if chosen && self.state.queue.choice.wallpaper.is_some() {
                prop_assert_eq!(&now.1, &face.1);
            } else if chosen && now.1 != face.1 {
                prop_assert!(self.state.error.as_ref().unwrap().contains("wallpaper"));
            }
            self.start_over();
            self.model.outdated = outdated;
            return Ok(());
        }
        let after = after.unwrap();
        if let Some(own) = own {
            self.note_own(own.file_name().unwrap().to_string_lossy().into_owned());
        }
        match &step {
            Step::Apply(change, _) => {
                let before = before.unwrap();
                prop_assert!(change.wallpaper.is_none() || before.revision() == seen);
                if change.theme.is_none() {
                    prop_assert_eq!(after.theme_id(), before.theme_id());
                }
                if change.wallpaper.is_none() && (change.theme.is_none() || before.wallpaper_pinned()) {
                    prop_assert_eq!(after.wallpaper_info(), before.wallpaper_info());
                }
                let mut wanted = *before.preferences();
                change.preferences.apply(&mut wanted);
                prop_assert_eq!(*after.preferences(), wanted);
                if let Some(WallpaperChange::Background(name)) = &change.wallpaper {
                    let shown = (after.theme_id().to_owned(), name.clone());
                    prop_assert!(self.clicked.contains(&shown), "{shown:?} was never chosen");
                }
            }
            Step::Undo(_) => {
                let before = before.unwrap();
                prop_assert_eq!(before.revision(), seen);
                prop_assert_eq!(before.undone(), Some(after.clone()));
            }
            Step::Reset => {
                self.state.finish(result);
                self.unseen = false;
                self.start_over();
                return Ok(());
            }
        }
        self.state.finish(result);
        prop_assert_eq!(self.state.saved(), &after);
        if std::mem::take(&mut self.unseen) {
            let not_undone = undoing && unchanged;
            self.learned(&face, waited, not_undone)?;
        }
        Ok(())
    }

    fn wallpaper_waits(&self) -> bool {
        self.state.queue.choice.wallpaper.is_some()
    }

    fn learned(&mut self, face: &Face, waited: bool, not_undone: bool) -> Checked {
        prop_assert!(!self.state.opening_picture() && !self.wallpaper_waits());
        if waited || self.model.opening || not_undone {
            self.refused()?;
        }
        let now = self.face();
        let base = face_of(self.state.promised().last().unwrap(), &self.own);
        prop_assert!(now.0 == face.0 || now.0 == base.0);
        for (name, value) in &now.2 {
            prop_assert!(*value == face.2[name] || *value == base.2[name], "{name}");
        }
        self.start_over();
        Ok(())
    }

    fn observe(&mut self) -> Checked {
        if self.sent.is_some() {
            return Ok(());
        }
        let face = self.face();
        let waited = self.wallpaper_waits();
        self.account.read(&mut self.state);
        if self.state.unreadable().is_some() {
            prop_assert!(!self.state.queue.unsaved());
            if waited || self.model.opening {
                self.refused()?;
            }
            self.model.opening = false;
            self.model.shown = self.model.settled.clone();
        } else if std::mem::take(&mut self.unseen) {
            self.learned(&face, waited, false)?;
        }
        Ok(())
    }

    fn elsewhere(&mut self, other: &Other) {
        let Some(before) = self.disk() else { return };
        let paths = &self.account.paths;
        let mut change = AppearanceChange::default();
        match other {
            Other::Theme(index) => change.theme = Some(THEMES[*index].into()),
            Other::Next => change.wallpaper = Some(WallpaperChange::Next),
            Other::Prefer(edits) => change.preferences = *edits,
            Other::Own => {
                let (picture, file) = self.take_picture();
                change.wallpaper = Some(WallpaperChange::Personal(picture));
                appearance::apply(&self.account.paths, &change).unwrap();
                self.note_own(file.path.file_name().unwrap().to_string_lossy().into_owned());
                self.unseen = true;
                return;
            }
            Other::Undo => {
                self.unseen |= appearance::undo(paths, None).is_ok();
                return;
            }
            Other::Damage => {
                if before.revision() != 0 {
                    fs::write(paths.theme_store().active_path(), b"partial").unwrap();
                    self.unseen = true;
                }
                return;
            }
        }
        self.unseen |= appearance::apply(paths, &change).is_ok_and(|saved| saved.changed);
    }

    fn act(&mut self, act: &Act) -> Result<bool, TestCaseError> {
        match act {
            Act::Write => self.write(true)?,
            Act::Refuse => self.write(false)?,
            Act::Observe => self.observe()?,
            Act::Opened(readable) => self.opened(*readable)?,
            Act::Elsewhere(other) => self.elsewhere(other),
            _ => self.person(act)?,
        }
        if self.sent.is_none() {
            self.sent = self.state.next();
            if matches!(self.sent, Some(Step::Apply(..))) {
                self.model.send();
            }
        }
        if self.state.unreadable().is_none() {
            prop_assert_eq!(self.face(), self.model.shown.face());
        }
        prop_assert_eq!(self.state.error.is_some(), self.told, "{:?}", self.state.error);
        let left = self.sent.is_some() || self.model.opening;
        prop_assert_eq!(self.state.queue.unsaved(), left);
        prop_assert_eq!(self.state.closes(), self.closing && !left);
        Ok(self.state.closes())
    }

    fn settle(&mut self) -> Checked {
        self.act(&Act::Opened(true))?;
        for _ in 0..8 {
            self.act(&Act::Write)?;
        }
        prop_assert!(!self.state.queue.unsaved());
        if self.unseen {
            self.act(&Act::Observe)?;
        }
        if let Some(saved) = self.disk() {
            prop_assert_eq!(self.state.saved(), &saved);
            prop_assert_eq!(Desk::of(&saved, &self.own).face(), self.face());
        }
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn what_was_shown_is_what_comes_true(
        fresh in proptest::bool::weighted(0.2),
        acts in proptest::collection::vec(quiet_act(), 1..24),
    ) {
        let mut window = Window::new(fresh);
        for act in &acts {
            if window.act(act)? {
                break;
            }
        }
        window.act(&Act::Opened(true))?;
        let promised = window.face();
        window.settle()?;
        prop_assert_eq!(&window.state.error, &None);
        prop_assert_eq!(Desk::of(&window.disk().unwrap(), &window.own).face(), promised);
    }

    #[test]
    fn refusals_are_seen_and_other_programs_are_never_overruled(
        fresh in proptest::bool::weighted(0.2),
        acts in proptest::collection::vec(any_act(), 1..28),
    ) {
        let mut window = Window::new(fresh);
        for act in &acts {
            if window.act(act)? {
                if window.unseen {
                    return Ok(());
                }
                break;
            }
        }
        window.settle()?;
    }
}
