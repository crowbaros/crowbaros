// SPDX-License-Identifier: MIT
//! Whatever the window shows after a person's last act is what the desktop becomes.

use super::*;
use crate::pages::appearance::state::{
    look::{Look, Picture},
    queue::changes_lock_wallpaper,
};
use crowbar_actions::appearance::{AppearanceRevision, LockWallpaperChange, Wallpaper};
use crowbar_theme::{
    cursor::CursorEdits,
    icons::IconEdits,
    lock_screen::LockScreenLayout,
    style::StyleEdits,
    typography::FontEdits,
    wallpaper::{Adjustments, Fit, Ground, Origin},
};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
enum Act {
    Theme(usize),
    Background(usize),
    Stale(usize, usize),
    Follow,
    Picture(usize),
    Plain(Plain),
    Fit(Fit),
    Tint,
    Keep,
    Dim(u8),
    LockFollows,
    LockPicture(usize),
    LockPlain(Plain),
    LockFit(Fit),
    LockTint,
    LockDim(u8),
    Release,
    Remove(usize),
    Prefer(Box<PreferenceEdits>),
    Undo,
    Draw,
    Close,
    Reset,
    Write,
    Refuse,
    Observe,
    Elsewhere(Other),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Themes,
    Style,
    Wallpapers,
    LockScreen,
}

impl Act {
    fn place(&self) -> Option<Place> {
        match self {
            Self::Theme(_) | Self::Background(_) | Self::Stale(..) | Self::Follow => Some(Place::Themes),
            Self::Prefer(_) => Some(Place::Style),
            Self::Picture(_) | Self::Plain(_) | Self::Fit(_) | Self::Tint | Self::Keep | Self::Dim(_) => {
                Some(Place::Wallpapers)
            }
            Self::LockFollows
            | Self::LockPicture(_)
            | Self::LockPlain(_)
            | Self::LockFit(_)
            | Self::LockTint
            | Self::LockDim(_) => Some(Place::LockScreen),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
enum Other {
    Theme(usize),
    Next,
    Own,
    Picture(usize),
    Plain(Plain),
    Keep(bool),
    Dim(u8),
    Prefer(Box<PreferenceEdits>),
    Lock(LockWallpaperChange),
    LockDim(u8),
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
        one(&LockScreenLayout::ALL, |e, v| e.lock_layout = v),
        one(&CardTimeout::ALL, |e, v| e.lock_card_timeout = v),
        one(&CardReveal::ALL, |e, v| e.lock_card_reveal = v),
        one(&[true, false], |e, v| e.lock_hide_clock = v),
        one(
            &[0, 15, ClockDim::MAX].map(|level| ClockDim::new(level).unwrap()),
            |e, v| e.lock_clock_dim = v,
        ),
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

fn carried<T: PartialEq>(desks: &[Desk], base: &Desk, part: impl Fn(&Desk) -> T) -> T {
    let changed = desks.windows(2).filter(|pair| part(&pair[0]) != part(&pair[1]));
    changed.map(|pair| part(&pair[1])).last().unwrap_or_else(|| part(base))
}

fn plain() -> impl Strategy<Value = Plain> {
    proptest::sample::select(Plain::ALL.to_vec())
}

fn dim() -> impl Strategy<Value = u8> {
    proptest::sample::select(vec![0_u8, 25, 40, 80])
}

fn quiet_act() -> impl Strategy<Value = Act> {
    prop_oneof![
        5 => (0_usize..THEMES.len()).prop_map(Act::Theme),
        4 => (0_usize..3).prop_map(Act::Background),
        1 => Just(Act::Follow),
        4 => (0..PICTURES.len()).prop_map(Act::Picture),
        2 => plain().prop_map(Act::Plain),
        1 => proptest::sample::select(Fit::ALL.to_vec()).prop_map(Act::Fit),
        1 => Just(Act::Tint),
        3 => Just(Act::Keep),
        3 => dim().prop_map(Act::Dim),
        4 => Just(Act::LockFollows),
        4 => (0..PICTURES.len()).prop_map(Act::LockPicture),
        2 => plain().prop_map(Act::LockPlain),
        1 => proptest::sample::select(Fit::ALL.to_vec()).prop_map(Act::LockFit),
        1 => Just(Act::LockTint),
        3 => dim().prop_map(Act::LockDim),
        2 => Just(Act::Release),
        1 => (0..OWN).prop_map(Act::Remove),
        5 => preference().prop_map(|edits| Act::Prefer(Box::new(edits))),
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
        2 => (0..PICTURES.len()).prop_map(Other::Picture),
        1 => plain().prop_map(Other::Plain),
        2 => any::<bool>().prop_map(Other::Keep),
        1 => dim().prop_map(Other::Dim),
        3 => preference().prop_map(|edits| Other::Prefer(Box::new(edits))),
        3 => prop_oneof![
            Just(LockWallpaperChange::FollowDesktop),
            Just(LockWallpaperChange::Own),
            (0..PICTURES.len()).prop_map(|index| LockWallpaperChange::Picture(source(index))),
            plain().prop_map(LockWallpaperChange::Plain),
        ]
        .prop_map(Other::Lock),
        1 => dim().prop_map(Other::LockDim),
        2 => Just(Other::Undo),
        1 => Just(Other::Damage),
    ];
    prop_oneof![
        24 => quiet_act(),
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
const OWN: usize = 3;
const PICTURES: [&str; 6] = [
    "@added/sea.png",
    "@added/dune.png",
    "@generated/pines.png",
    "harbor/harbor-east.png",
    "harbor/harbor-west.png",
    "nullkeel-light/hoarfrost.png",
];

fn source(index: usize) -> Source {
    PICTURES[index].parse().unwrap()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Backdrop {
    Picture(String),
    Pixels(String),
    Plain(Plain, Option<Ground>),
    Builtin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Desk {
    theme: String,
    background: Option<String>,
    backdrop: Backdrop,
    keep: bool,
    adjustments: Adjustments,
    preferences: AppearancePreferences,
    lock: Option<(Backdrop, Adjustments)>,
}

type Face = (
    String,
    Backdrop,
    bool,
    Adjustments,
    Fields,
    Option<(Backdrop, Adjustments)>,
);

impl Desk {
    fn of(revision: &AppearanceRevision, own: &BTreeMap<String, String>) -> Self {
        let saved = revision.choice();
        let setup = saved.wallpaper();
        let backdrop = match (setup.plain, revision.wallpaper_source(), saved.wallpaper_info()) {
            (Some(plain), ..) => Backdrop::Plain(plain.kind, plain.kept),
            (None, Some(source), _) => Backdrop::Picture(source.to_string()),
            (None, None, Some(info)) => {
                assert_eq!(info.origin, Origin::Personal);
                Backdrop::Pixels(own[&info.revision].clone())
            }
            (None, None, None) => Backdrop::Builtin,
        };
        let lock = saved.lock_wallpaper().map(|lock| {
            let backdrop = match (lock.setup.plain, lock.setup.source, saved.lock_wallpaper_info()) {
                (Some(plain), ..) => Backdrop::Plain(plain.kind, plain.kept),
                (None, Some(source), _) => Backdrop::Picture(source.to_string()),
                (None, None, Some(info)) => Backdrop::Pixels(own[&info.revision].clone()),
                (None, None, None) => Backdrop::Builtin,
            };
            (backdrop, lock.setup.adjustments)
        });
        Self {
            lock,
            theme: saved.theme_id().to_owned(),
            background: saved.background().map(str::to_owned),
            backdrop,
            keep: setup.keep,
            adjustments: setup.adjustments,
            preferences: *saved.preferences(),
        }
    }

    fn on_show(look: &Look<'_>, own: &BTreeMap<String, String>) -> Self {
        let setup = look.setup();
        let shown = |look: &Look<'_>| match (look.setup().plain, look.source(), look.info()) {
            (Some(plain), ..) => Backdrop::Plain(plain.kind, plain.kept),
            (None, Some(source), _) => Backdrop::Picture(source.to_string()),
            (None, None, Some(info)) => Backdrop::Pixels(own[&info.revision].clone()),
            (None, None, None) => Backdrop::Builtin,
        };
        let lock = look.lock.as_ref().map(|lock| (shown(lock), lock.setup().adjustments));
        let backdrop = shown(look);
        Self {
            lock,
            theme: look.theme().to_owned(),
            background: look.background.map(str::to_owned),
            backdrop,
            keep: setup.keep,
            adjustments: setup.adjustments,
            preferences: look.preferences,
        }
    }

    fn face(&self) -> Face {
        let Self {
            theme,
            backdrop,
            keep,
            adjustments,
            preferences,
            lock,
            ..
        } = self.clone();
        (theme, backdrop, keep, adjustments, fields(preferences), lock)
    }

    fn theme_picture(&self) -> Option<&str> {
        let Backdrop::Picture(picture) = &self.backdrop else {
            return None;
        };
        let (theme, name) = picture.split_once('/')?;
        (theme == self.theme).then_some(name)
    }

    fn is_own(&self) -> bool {
        !self.keep && (self.backdrop == Backdrop::Builtin || self.theme_picture().is_some())
    }
}

struct Model {
    settled: Desk,
    waiting: Vec<Desk>,
    back: Option<Desk>,
    shown: Desk,
    chose_wallpaper: bool,
    memory: BTreeMap<String, Option<String>>,
    grounds: BTreeMap<String, [Ground; 2]>,
    gone: BTreeSet<String>,
    held: bool,
    outdated: bool,
}

impl Model {
    fn ground(&self, kind: Plain) -> Ground {
        self.grounds[&self.shown.theme][kind as usize]
    }

    fn before(&self) -> &Desk {
        self.waiting.last().unwrap_or(&self.settled)
    }

    fn start_another(&mut self) {
        self.waiting.push(self.shown.clone());
        self.chose_wallpaper = false;
    }

    fn part_from_lock_screen(&mut self) {
        if self.shown.lock != self.before().lock {
            self.start_another();
        }
    }

    fn change_lock(&mut self, backdrop: Option<Backdrop>) {
        if self.before().lock.is_some() && self.shown.lock.is_none() {
            self.start_another();
        }
        let copied = match &self.shown.backdrop {
            Backdrop::Plain(kind, kept) => Backdrop::Plain(*kind, Some(kept.unwrap_or_else(|| self.ground(*kind)))),
            other => other.clone(),
        };
        let own = self.shown.lock.take().unwrap_or((copied, self.shown.adjustments));
        self.shown.lock = Some((backdrop.unwrap_or(own.0), own.1));
    }

    fn remembered(&self, theme: &str) -> Option<String> {
        let mut looks = self.waiting.iter().rev().chain([&self.settled]);
        match looks.find(|desk| desk.theme == theme) {
            Some(desk) => desk.background.clone(),
            None => self.memory[theme].clone(),
        }
    }

    fn show_own(&mut self) {
        self.shown.background = self.remembered(&self.shown.theme);
        self.shown.backdrop = match &self.shown.background {
            Some(name) => Backdrop::Picture(format!("{}/{name}", self.shown.theme)),
            None => Backdrop::Builtin,
        };
        self.chose_wallpaper = self.shown.theme != self.before().theme
            || self.shown.background != self.before().background
            || self.shown.backdrop != self.before().backdrop;
    }

    fn choose_theme(&mut self, theme: &str) -> bool {
        if self.shown.keep && self.shown.backdrop == Backdrop::Builtin {
            if self.before().backdrop == Backdrop::Builtin {
                self.chose_wallpaper = false;
            } else {
                self.start_another();
            }
        }
        let stays = self.shown.keep || matches!(self.shown.backdrop, Backdrop::Plain(..));
        let new_ground = self.chose_wallpaper && matches!(self.shown.backdrop, Backdrop::Plain(..)) && self.shown.keep;
        self.shown.theme = theme.to_owned();
        self.shown.background = self.remembered(theme);
        if !stays {
            self.show_own();
        } else if (theme != self.before().theme || self.chose_wallpaper)
            && let Some(name) = self.shown.theme_picture()
        {
            self.shown.background = Some(name.to_owned());
        }
        !new_ground
    }

    fn choose_background(&mut self, name: &str) {
        self.shown.background = Some(name.to_owned());
        self.shown.backdrop = Backdrop::Picture(format!("{}/{name}", self.shown.theme));
        self.shown.keep = false;
        self.chose_wallpaper = true;
    }

    fn choose_picture(&mut self, picture: String) {
        self.shown.backdrop = Backdrop::Picture(picture);
        self.shown.background = self
            .shown
            .theme_picture()
            .map(str::to_owned)
            .or_else(|| self.remembered(&self.shown.theme));
        self.chose_wallpaper = true;
    }

    fn choose_plain(&mut self, kind: Plain) {
        self.shown.background = self.remembered(&self.shown.theme);
        self.shown.backdrop = Backdrop::Plain(kind, self.shown.keep.then(|| self.ground(kind)));
        self.chose_wallpaper = self.shown.theme != self.before().theme
            || self.before().keep
            || self.before().backdrop != Backdrop::Plain(kind, None);
    }

    fn keep(&mut self, on: bool) -> bool {
        self.shown.keep = on;
        if !on && !self.before().keep && !self.chose_wallpaper && self.shown.theme != self.before().theme {
            match &self.shown.backdrop {
                Backdrop::Picture(picture) if !self.gone.contains(picture) => self.choose_picture(picture.clone()),
                Backdrop::Plain(..) => {}
                _ => return false,
            }
        }
        let Backdrop::Plain(kind, _) = self.shown.backdrop else {
            return true;
        };
        let stayed = !self.chose_wallpaper && self.shown.theme == self.before().theme;
        let earlier = match self.before().backdrop {
            Backdrop::Plain(_, kept) if stayed => kept,
            _ => None,
        };
        let kept = on.then(|| earlier.unwrap_or_else(|| self.ground(kind)));
        self.shown.backdrop = Backdrop::Plain(kind, kept);
        self.chose_wallpaper |= on && self.shown.theme != self.before().theme;
        true
    }

    fn remember(&mut self) {
        let Desk { theme, background, .. } = self.settled.clone();
        self.memory.insert(theme, background);
    }

    fn send(&mut self) {
        let ahead = !self.waiting.is_empty();
        let sent = if ahead {
            self.waiting.remove(0)
        } else {
            self.shown.clone()
        };
        if std::mem::take(&mut self.outdated) || sent != self.settled {
            self.back = Some(std::mem::replace(&mut self.settled, sent));
            self.remember();
        }
        self.chose_wallpaper &= ahead;
    }

    fn undo(&mut self, waits: bool) {
        if let Some(before) = self.waiting.pop() {
            self.shown = before;
            return;
        }
        if !waits && let Some(back) = self.back.take() {
            self.back = Some(std::mem::replace(&mut self.settled, back));
            self.remember();
        }
        self.shown = self.settled.clone();
        self.chose_wallpaper = false;
    }
}

struct Window {
    account: Account,
    state: AppearanceState,
    model: Model,
    place: Place,
    sent: Option<Step>,
    own: BTreeMap<String, String>,
    pictures: usize,
    seen: BTreeSet<String>,
    removing: Vec<Source>,
    unseen: bool,
    told: bool,
    unread: bool,
    closing: bool,
}

type Checked = Result<(), TestCaseError>;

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
        for (index, picture) in PICTURES.iter().take(OWN).enumerate() {
            let shade = 100 + u8::try_from(index).unwrap();
            assert_eq!(account.add(picture, shade).to_string(), *picture);
        }
        if !fresh {
            account.apply_theme("nullkeel-dark", "signal-feather.png");
        }
        let state = account.open();
        let desk = Desk::of(state.latest().unwrap(), &BTreeMap::new());
        let grounds = THEMES.map(|id| {
            let theme = state.entry(id).unwrap().theme();
            let colors = crowbar_theme::accessibility::display_colors(theme.appearance, &theme.colors).colors;
            (id.to_owned(), Plain::ALL.map(|kind| kind.ground(&colors)))
        });
        let model = Model {
            settled: desk.clone(),
            waiting: Vec::new(),
            back: None,
            shown: desk,
            chose_wallpaper: false,
            memory: BTreeMap::new(),
            grounds: grounds.into(),
            gone: BTreeSet::new(),
            held: false,
            outdated: false,
        };
        let mut window = Self {
            account,
            state,
            model,
            place: Place::Themes,
            sent: None,
            own: BTreeMap::new(),
            pictures: 0,
            seen: BTreeSet::new(),
            removing: Vec::new(),
            unseen: false,
            told: false,
            unread: false,
            closing: false,
        };
        window.start_over();
        window
    }

    fn face(&self) -> Face {
        Desk::on_show(&self.state.look(), &self.own).face()
    }

    fn builtin(&self) -> Option<Wallpaper> {
        let look = self.state.look();
        (self.face().1 == Backdrop::Builtin).then_some(look.builtin)
    }

    fn disk(&self) -> Option<AppearanceRevision> {
        let read = appearance::load_for_edit(&self.account.paths).ok();
        read.map(|(latest, _)| latest)
    }

    fn waiting_desks(&self) -> Vec<Desk> {
        let (ahead, looks) = (self.state.queue.ahead.len(), self.state.promised());
        let waiting = looks[looks.len() - ahead..].iter();
        waiting.map(|look| Desk::on_show(look, &self.own)).collect()
    }

    fn start_over(&mut self) {
        let latest = self.state.latest().unwrap();
        let saved = latest.choice();
        let mut settled = Desk::of(latest, &self.own);
        let undone = latest.undone(&self.account.paths);
        let mut back = undone.map(|undone| Desk::of(&undone, &self.own));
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
        let waiting = self.waiting_desks();
        let model = &mut self.model;
        model.shown = Desk::on_show(&self.state.look(), &self.own);
        model.waiting = waiting;
        model.settled = settled;
        model.back = back;
        model.memory = memory;
        model.chose_wallpaper = self.state.queue.choice.wallpaper.is_some();
        model.outdated = false;
        model.remember();
    }

    fn take_picture(&mut self) -> (PersonalPicture, String) {
        self.pictures += 1;
        let name = format!("own-{}.png", self.pictures);
        let path = self.account.dir.path().join(&name);
        draw(&path, u8::try_from(self.pictures).unwrap());
        (PersonalPicture::read(&path).unwrap(), name)
    }

    fn note_own(&mut self, name: String) {
        let latest = self.disk().unwrap();
        let revision = latest.choice().wallpaper_info().unwrap().revision.clone();
        self.own.insert(revision, name);
    }

    fn chose(&mut self, taken: bool) -> Checked {
        if taken {
            prop_assert_eq!(&self.state.error, &None);
            self.told = false;
            self.unread = false;
            self.model.held = false;
        }
        Ok(())
    }

    fn change_desktop(&mut self, taken: bool) {
        if taken {
            self.model.part_from_lock_screen();
        }
    }

    fn adjust_lock(&mut self, edits: SetupEdits) -> Checked {
        self.state.adjust_on(WallpaperTarget::Lock, edits);
        let Some((_, adjustments)) = &mut self.model.shown.lock else {
            return Ok(());
        };
        let mut setup = crowbar_theme::wallpaper::Setup {
            adjustments: *adjustments,
            ..Default::default()
        };
        edits.apply(&mut setup);
        *adjustments = setup.adjustments;
        self.chose(true)
    }

    fn person(&mut self, act: &Act) -> Checked {
        let shown = self.model.shown.theme.clone();
        let ignores = !self.state.editable();
        match *act {
            Act::Theme(index) => {
                let look = self.state.look();
                let drawn = match look.picture {
                    Picture::Saved => look.record().wallpaper_info().is_none(),
                    _ => look.picture == Picture::Builtin,
                };
                let taken = self.state.choose_theme(THEMES[index]);
                prop_assert!(taken || ignores || shown == THEMES[index]);
                self.change_desktop(taken);
                let known = |model: &mut Model| model.choose_theme(THEMES[index]) && !(drawn && model.shown.keep);
                if taken && shown != THEMES[index] && !known(&mut self.model) {
                    self.model.shown = Desk::on_show(&self.state.look(), &self.own);
                }
                self.chose(taken)
            }
            Act::Background(index) => {
                let entry = self.state.entry(&shown).unwrap();
                let Some(name) = entry.theme().backgrounds.get(index).cloned() else {
                    return Ok(());
                };
                let taken = self.state.choose_background(&shown, &name);
                let picture = format!("{shown}/{name}");
                let on_show = self.model.shown.backdrop == Backdrop::Picture(picture.clone());
                prop_assert!(taken || ignores || on_show);
                self.change_desktop(taken);
                if taken {
                    self.model.choose_background(&name);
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
                prop_assert_eq!(taken, !ignores && !self.model.shown.is_own());
                self.change_desktop(taken);
                if taken {
                    self.model.show_own();
                    self.model.shown.keep = false;
                }
                self.chose(taken)
            }
            Act::Picture(index) => {
                let source = source(index);
                let on_show = self.model.shown.backdrop == Backdrop::Picture(source.to_string());
                if self.removing.contains(&source) || on_show {
                    return Ok(());
                }
                let taken = self.state.choose_wallpaper(&Choice::Picture(source.clone()));
                prop_assert!(taken != ignores);
                self.change_desktop(taken);
                if taken {
                    self.model.choose_picture(source.to_string());
                }
                self.chose(taken)
            }
            Act::Plain(kind) => {
                let taken = self.state.choose_wallpaper(&Choice::Plain(kind));
                let on_show = matches!(self.model.shown.backdrop, Backdrop::Plain(shown, _) if shown == kind);
                prop_assert!(taken != (ignores || on_show));
                self.change_desktop(taken);
                if taken {
                    self.model.choose_plain(kind);
                }
                self.chose(taken)
            }
            Act::Fit(_) | Act::Tint | Act::Keep | Act::Dim(_) if ignores => Ok(()),
            Act::LockFit(_) | Act::LockTint | Act::LockDim(_) if ignores => Ok(()),
            Act::LockFollows => {
                let follows = self.model.shown.lock.is_none();
                let taken = self.state.follow_desktop(!follows);
                prop_assert!(taken != ignores);
                if taken && follows {
                    self.model.change_lock(None);
                } else if taken {
                    self.model.shown.lock = None;
                }
                self.chose(taken)
            }
            Act::LockPicture(index) => {
                let source = source(index);
                let picture = Backdrop::Picture(source.to_string());
                let on_show = self
                    .model
                    .shown
                    .lock
                    .as_ref()
                    .is_some_and(|(shown, _)| *shown == picture);
                if self.removing.contains(&source) || on_show {
                    return Ok(());
                }
                let choice = Choice::Picture(source);
                let taken = self.state.choose_wallpaper_on(WallpaperTarget::Lock, &choice);
                prop_assert!(taken != ignores);
                if taken {
                    self.model.change_lock(Some(picture));
                }
                self.chose(taken)
            }
            Act::LockPlain(kind) => {
                let plain = Backdrop::Plain(kind, Some(self.model.ground(kind)));
                let on_show = self.model.shown.lock.as_ref().is_some_and(|(shown, _)| *shown == plain);
                let choice = Choice::Plain(kind);
                let taken = self.state.choose_wallpaper_on(WallpaperTarget::Lock, &choice);
                prop_assert!(taken != (ignores || on_show));
                if taken {
                    self.model.change_lock(Some(plain));
                }
                self.chose(taken)
            }
            Act::LockFit(fit) => self.adjust_lock(SetupEdits {
                fit: Some(fit),
                ..SetupEdits::default()
            }),
            Act::LockTint => {
                let tint = self.model.shown.lock.as_ref().map(|(_, adjustments)| !adjustments.tint);
                self.adjust_lock(SetupEdits {
                    tint,
                    ..SetupEdits::default()
                })
            }
            Act::LockDim(percent) => {
                let dim = Dim::new(percent).unwrap();
                self.state.hold_dim(WallpaperTarget::Lock, dim);
                let Some((_, adjustments)) = &mut self.model.shown.lock else {
                    return Ok(());
                };
                adjustments.dim = dim;
                self.chose(true)?;
                self.model.held = true;
                Ok(())
            }
            Act::Fit(fit) => {
                self.state.adjust(SetupEdits {
                    fit: Some(fit),
                    ..SetupEdits::default()
                });
                self.change_desktop(true);
                self.model.shown.adjustments.fit = fit;
                self.chose(true)
            }
            Act::Tint => {
                let tint = !self.model.shown.adjustments.tint;
                self.state.adjust(SetupEdits {
                    tint: Some(tint),
                    ..SetupEdits::default()
                });
                self.change_desktop(true);
                self.model.shown.adjustments.tint = tint;
                self.chose(true)
            }
            Act::Keep => {
                let keep = !self.model.shown.keep;
                self.state.adjust(SetupEdits {
                    keep: Some(keep),
                    ..SetupEdits::default()
                });
                self.change_desktop(true);
                if !self.model.keep(keep) {
                    self.model.shown = Desk::on_show(&self.state.look(), &self.own);
                }
                self.chose(true)
            }
            Act::Dim(percent) => {
                let dim = Dim::new(percent).unwrap();
                self.state.hold_dim(WallpaperTarget::Desktop, dim);
                self.change_desktop(true);
                self.model.shown.adjustments.dim = dim;
                self.chose(true)?;
                self.model.held = true;
                Ok(())
            }
            Act::Release => {
                self.state.release();
                self.model.held = false;
                Ok(())
            }
            Act::Remove(index) => {
                self.removing.push(source(index));
                Ok(())
            }
            Act::Prefer(_) if ignores => Ok(()),
            Act::Prefer(ref edits) => {
                self.state.edit(|preferences| edits.apply(preferences));
                edits.apply(&mut self.model.shown.preferences);
                self.chose(true)
            }
            Act::Undo => {
                let waits = self.waits();
                let undoes = waits || self.model.back.is_some();
                let taken = self.state.undo();
                prop_assert!(taken || ignores || !undoes);
                if taken {
                    self.model.undo(waits);
                }
                self.chose(taken)
            }
            Act::Draw => {
                self.state.drawn();
                self.unread = false;
                Ok(())
            }
            Act::Close => {
                let waits = self.state.close_once_saved(false);
                let left = self.left();
                let unread = std::mem::take(&mut self.unread);
                prop_assert_eq!(waits, left || unread);
                prop_assert_eq!(self.state.calls_back(), unread);
                self.closing = left && !unread;
                self.model.held &= unread;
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

    fn left(&self) -> bool {
        self.sent.is_some() || self.waits()
    }

    fn waits(&self) -> bool {
        !self.model.waiting.is_empty()
            || self.model.shown != self.model.settled
            || ((self.model.outdated || self.model.held) && self.state.queue.waiting())
    }

    fn remove(&mut self) {
        for source in &self.removing {
            if !self.state.needs(source) && appearance::remove_wallpaper(&self.account.paths, source).is_ok() {
                self.state.forget_wallpaper(source);
                self.model.gone.insert(source.to_string());
            }
        }
    }

    fn write(&mut self, allowed: bool) -> Checked {
        let Some(step) = self.sent.take() else { return Ok(()) };
        let before = self.disk();
        let face = self.face();
        let waited = self.wallpaper_waits();
        let next = self.state.queue.choice.clone();
        let lock_waited = self.lock_waits();
        let kept = self.kept();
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
            let mut desks = vec![self.model.settled.clone()];
            desks.extend(self.model.waiting.iter().cloned());
            desks.push(self.model.shown.clone());
            let outdated = result.as_ref().is_err_and(|error| error.kind == ErrorKind::Conflict);
            self.state.finish(result);
            self.refused()?;
            if outdated {
                prop_assert_eq!(self.kept(), kept);
                prop_assert!(!self.wallpaper_waits());
            }
            if matches!(step, Step::Reset) {
                return Ok(());
            }
            let now = self.face();
            let base = Desk::of(self.state.latest().unwrap(), &self.own);
            prop_assert_eq!(&now.0, &carried(&desks, &base, |desk| desk.theme.clone()));
            let adjustments = Adjustments {
                fit: carried(&desks, &base, |desk| desk.adjustments.fit),
                dim: carried(&desks, &base, |desk| desk.adjustments.dim),
                tint: carried(&desks, &base, |desk| desk.adjustments.tint),
            };
            prop_assert_eq!(now.3, adjustments);
            for (name, value) in &now.4 {
                let kept = carried(&desks, &base, |desk| fields(desk.preferences)[name].clone());
                prop_assert_eq!(value, &kept, "{}", name);
            }
            let backdrop = |face: &Face| face.5.clone().map(|(backdrop, _)| backdrop);
            if lock_waited && !self.lock_waits() && backdrop(&now) != backdrop(&face) {
                prop_assert!(self.state.error.as_ref().unwrap().contains("lock screen"));
            } else if lock_waited {
                prop_assert_eq!(backdrop(&now), backdrop(&face));
            }
            let waits = self.state.queue.choice.wallpaper.is_some();
            if waits && matches!(next.wallpaper, Some(WallpaperChange::Picture(_))) {
                prop_assert_eq!(&now.1, &face.1);
            } else if chosen
                && !waits
                && now.1 != face.1
                && !matches!((&now.1, &face.1), (Backdrop::Plain(a, _), Backdrop::Plain(b, _)) if a == b)
            {
                prop_assert!(self.state.error.as_ref().unwrap().contains("wallpaper"));
            }
            self.start_over();
            self.model.outdated = outdated;
            return Ok(());
        }
        let after = after.unwrap();
        match &step {
            Step::Apply(change, _) => {
                let (before, after) = (before.unwrap(), after.choice());
                let before = before.choice();
                let about_the_wallpaper =
                    change.wallpaper.is_some() || change.setup.keep.is_some() || changes_lock_wallpaper(change);
                if !changes_lock_wallpaper(change) {
                    prop_assert_eq!(after.lock_wallpaper(), before.lock_wallpaper());
                    prop_assert_eq!(after.lock_wallpaper_info(), before.lock_wallpaper_info());
                }
                prop_assert!(!about_the_wallpaper || before.revision() == seen);
                if change.theme.is_none() {
                    prop_assert_eq!(after.theme_id(), before.theme_id());
                }
                if change.wallpaper.is_none() && (change.theme.is_none() || before.wallpaper_pinned()) {
                    prop_assert_eq!(after.wallpaper_info(), before.wallpaper_info());
                }
                let mut wanted = *before.preferences();
                change.preferences.apply(&mut wanted);
                prop_assert_eq!(*after.preferences(), wanted);
                let mut setup = before.wallpaper().clone();
                change.setup.apply(&mut setup);
                prop_assert_eq!(after.wallpaper().adjustments, setup.adjustments);
                let picture = match &change.wallpaper {
                    Some(WallpaperChange::Background(name)) => Some(format!("{}/{name}", after.theme_id())),
                    Some(WallpaperChange::Picture(source)) => Some(source.to_string()),
                    _ => None,
                };
                if let Some(picture) = picture {
                    prop_assert!(self.seen.contains(&picture), "{picture} was never on show");
                }
            }
            Step::Undo(_) => {
                let before = before.unwrap();
                prop_assert_eq!(before.choice().revision(), seen);
                prop_assert_eq!(before.choice().undone(), Some(after.choice().clone()));
            }
            Step::Reset => {
                self.state.finish(result);
                self.unseen = false;
                self.start_over();
                return Ok(());
            }
        }
        self.state.finish(result);
        prop_assert_eq!(self.state.latest(), Some(&after));
        if std::mem::take(&mut self.unseen) {
            let not_undone = undoing && unchanged;
            self.learned(&face, waited, not_undone)?;
        }
        Ok(())
    }

    fn wallpaper_waits(&self) -> bool {
        self.lock_waits()
            || self
                .waiting_changes()
                .any(|choice| choice.wallpaper.is_some() || choice.setup.keep.is_some())
    }

    fn waiting_changes(&self) -> impl Iterator<Item = &AppearanceChange> {
        self.state.queue.ahead.iter().chain([&self.state.queue.choice])
    }

    fn lock_waits(&self) -> bool {
        self.waiting_changes().any(changes_lock_wallpaper)
    }

    fn kept(&self) -> Vec<AppearanceChange> {
        let kept = self.waiting_changes().map(|choice| AppearanceChange {
            theme: choice.theme.clone(),
            preferences: choice.preferences,
            setup: SetupEdits {
                keep: None,
                ..choice.setup
            },
            ..AppearanceChange::default()
        });
        kept.filter(|choice| !choice.is_empty()).collect()
    }

    fn learned(&mut self, face: &Face, waited: bool, not_undone: bool) -> Checked {
        prop_assert!(!self.wallpaper_waits());
        if waited || not_undone {
            self.refused()?;
        }
        let now = self.face();
        let base = Desk::on_show(self.state.promised().last().unwrap(), &self.own).face();
        prop_assert!(now.0 == face.0 || now.0 == base.0);
        prop_assert!(now.3.dim == face.3.dim || now.3.dim == base.3.dim);
        for (name, value) in &now.4 {
            prop_assert!(*value == face.4[name] || *value == base.4[name], "{name}");
        }
        prop_assert_eq!(&now.5, &base.5);
        self.start_over();
        Ok(())
    }

    fn observe(&mut self) -> Checked {
        if self.sent.is_some() {
            return Ok(());
        }
        let face = self.face();
        let wallpaper_waited = self.wallpaper_waits();
        let waited = self.model.shown != self.model.settled;
        self.account.read(&mut self.state);
        if self.state.unreadable().is_some() {
            prop_assert!(!self.state.queue.unsaved());
            if waited {
                self.refused()?;
            }
            self.model.held = false;
            self.model.waiting.clear();
            self.model.shown = self.model.settled.clone();
        } else if std::mem::take(&mut self.unseen) {
            self.learned(&face, wallpaper_waited, false)?;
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
            Other::Picture(index) => change.wallpaper = Some(WallpaperChange::Picture(source(*index))),
            Other::Plain(kind) => change.wallpaper = Some(WallpaperChange::Plain(*kind)),
            Other::Keep(keep) => change.setup.keep = Some(*keep),
            Other::Dim(percent) => change.setup.dim = Dim::new(*percent),
            Other::Prefer(edits) => change.preferences = **edits,
            Other::Lock(wallpaper) => change.lock_wallpaper = Some(wallpaper.clone()),
            Other::LockDim(percent) => change.lock_setup.dim = Dim::new(*percent),
            Other::Own => {
                let (picture, name) = self.take_picture();
                change.wallpaper = Some(WallpaperChange::Personal(picture));
                appearance::apply(&self.account.paths, &change).unwrap();
                self.note_own(name);
                self.unseen = true;
                return;
            }
            Other::Undo => {
                self.unseen |= appearance::undo(paths, None).is_ok();
                return;
            }
            Other::Damage => {
                if before.choice().revision() != 0 {
                    fs::write(paths.theme_store().active_path(), b"partial").unwrap();
                    self.unseen = true;
                }
                return;
            }
        }
        self.unseen |= appearance::apply(paths, &change).is_ok_and(|saved| saved.changed);
    }

    fn go(&mut self, place: Place) -> Result<bool, TestCaseError> {
        let left = std::mem::replace(&mut self.place, place);
        let adjusts = matches!(left, Place::Wallpapers | Place::LockScreen);
        Ok(adjusts && place != left && self.act(&Act::Release)?)
    }

    fn act(&mut self, act: &Act) -> Result<bool, TestCaseError> {
        if let Some(place) = act.place()
            && self.go(place)?
        {
            return Ok(true);
        }
        match act {
            Act::Write => self.write(true)?,
            Act::Refuse => self.write(false)?,
            Act::Observe => self.observe()?,
            Act::Elsewhere(other) => self.elsewhere(other),
            _ => self.person(act)?,
        }
        let collapsed = self.model.waiting.len() > self.state.queue.ahead.len();
        if collapsed {
            let last = self.model.waiting.last().map(Desk::face);
            prop_assert!(self.model.outdated || last == Some(self.model.shown.face()));
            self.model.waiting = self.waiting_desks();
        }
        if collapsed || matches!(act, Act::Undo) {
            self.model.chose_wallpaper = self.state.queue.choice.wallpaper.is_some();
        }
        prop_assert_eq!(self.model.waiting.len(), self.state.queue.ahead.len());
        if self.sent.is_none() {
            self.sent = self.state.next();
            if let Some(Step::Apply(change, _)) = &self.sent {
                let follows = change.lock_wallpaper == Some(LockWallpaperChange::FollowDesktop);
                prop_assert!(!follows || change.lock_setup.is_empty(), "{change:?}");
                self.model.send();
            }
        }
        self.remove();
        let face = self.face();
        for backdrop in [Some(face.1), face.5.map(|(backdrop, _)| backdrop)] {
            if let Some(Backdrop::Picture(picture)) = backdrop {
                self.seen.insert(picture);
            }
        }
        if self.state.unreadable().is_none() {
            prop_assert_eq!(self.face(), self.model.shown.face());
        }
        prop_assert_eq!(self.state.error.is_some(), self.told, "{:?}", self.state.error);
        let left = self.left();
        prop_assert_eq!(self.state.queue.unsaved(), left);
        prop_assert_eq!(self.state.closes(false), self.closing && !left);
        Ok(self.state.closes(false))
    }

    fn settle(&mut self) -> Checked {
        self.act(&Act::Release)?;
        for _ in 0..64 {
            if self.sent.is_none() {
                break;
            }
            self.act(&Act::Write)?;
        }
        prop_assert!(!self.state.queue.unsaved());
        if self.unseen {
            self.act(&Act::Observe)?;
        }
        if let Some(saved) = self.disk() {
            prop_assert_eq!(self.state.latest(), Some(&saved));
            prop_assert_eq!(Desk::of(&saved, &self.own).face(), self.face());
            prop_assert!(
                self.builtin()
                    .is_none_or(|shown| shown == saved.choice().builtin_wallpaper())
            );
        }
        Ok(())
    }
}

#[test]
fn a_released_builtin_belongs_to_a_theme_that_lists_it() -> Checked {
    for (saved_first, remembered) in [(false, "signal-feather.png"), (true, "hoarfrost.png")] {
        let mut window = Window::new(false);
        window.act(&Act::Theme(4))?;
        window.act(&Act::Keep)?;
        window.act(&Act::Theme(1))?;
        if saved_first {
            window.settle()?;
        }
        window.act(&Act::Keep)?;
        window.act(&Act::Follow)?;
        let selected = Some("signal-feather.png");
        assert_eq!(window.state.selected_background().as_deref(), selected);
        assert!(!window.state.setup().keep);
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.state.latest().unwrap().selected_background(), selected);
        assert_eq!(window.state.saved().background(), Some(remembered));

        window.act(&Act::Theme(2))?;
        window.act(&Act::Theme(1))?;
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.state.latest().unwrap().selected_background(), Some(remembered));
    }
    Ok(())
}

#[test]
fn cancelling_a_kept_theme_switch_leaves_the_remembered_background_alone() -> Checked {
    use Act::{Keep, Theme, Write};
    for fresh in [false, true] {
        let mut window = Window::new(fresh);
        for act in [Theme(4), Keep, Theme(1), Write, Theme(3), Theme(1)] {
            assert!(!window.act(&act)?);
        }
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.state.saved().background(), Some("hoarfrost.png"));
        assert_eq!(
            window.state.latest().unwrap().selected_background(),
            Some("signal-feather.png")
        );
    }
    Ok(())
}

#[test]
fn following_a_kept_builtin_after_release_agrees_with_the_finished_switch() -> Checked {
    use Act::{Follow, Keep, LockFollows, Theme, Write};
    for (theme, lock) in [(1, true), (1, false), (3, true), (3, false)] {
        let mut window = Window::new(false);
        for act in [Theme(4), Keep, Write, Write, Theme(theme), Keep] {
            assert!(!window.act(&act)?);
        }
        if lock {
            window.act(&LockFollows)?;
        }
        let shown = window.face();
        window.act(&Follow)?;
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.face(), shown);
        assert!(!window.state.setup().keep);
    }
    Ok(())
}

#[test]
fn returning_to_the_theme_with_a_keep_release_in_flight_saves_the_preview() -> Checked {
    use Act::{Follow, Keep, Theme, Write};
    for tail in [
        [Write, Write, Keep, Theme(2), Theme(1)],
        [Write, Keep, Write, Theme(2), Theme(1)],
        [Write, Keep, Write, Keep, Follow],
    ] {
        let mut window = Window::new(false);
        for act in [Theme(4), Keep, Theme(1)].iter().chain(&tail) {
            assert!(!window.act(act)?);
        }
        let shown = window.face();
        assert_eq!(window.state.selected_background().as_deref(), Some("hoarfrost.png"));
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.face(), shown);
        assert!(!window.state.setup().keep);
        assert_eq!(
            window.state.latest().unwrap().selected_background(),
            Some("hoarfrost.png")
        );
    }
    Ok(())
}

#[test]
fn choosing_the_picture_on_show_also_remembers_it_for_the_next_visit() -> Checked {
    use Act::{Background, Keep, Theme, Write};
    for release in [[Keep, Write], [Write, Keep]] {
        let mut window = Window::new(false);
        for act in [Theme(4), Keep, Theme(1), Write]
            .iter()
            .chain(&release)
            .chain(&[Background(0), Background(1)])
        {
            assert!(!window.act(act)?);
        }
        let selected = Some("signal-feather.png");
        assert_eq!(window.state.selected_background().as_deref(), selected);
        window.settle()?;
        assert_eq!(window.state.saved().background(), selected);
        window.act(&Theme(2))?;
        window.settle()?;
        window.act(&Theme(1))?;
        window.settle()?;
        assert_eq!(window.state.latest().unwrap().selected_background(), selected);
    }
    Ok(())
}

#[test]
fn keeping_the_builtin_survives_replacing_a_queued_theme() -> Checked {
    use Act::{Keep, Theme, Write};
    let mut window = Window::new(false);
    for act in [Theme(4), Keep, Theme(1), Write, Write, Keep, Theme(4), Keep] {
        assert!(!window.act(&act)?);
    }
    let builtin = window.builtin().unwrap().background_filename();
    assert_eq!(builtin, "signal-feather.png");
    window.act(&Theme(1))?;
    assert_eq!(window.state.selected_background().as_deref(), Some(builtin));
    window.settle()?;
    assert!(window.state.setup().keep);
    assert_eq!(window.state.latest().unwrap().selected_background(), Some(builtin));
    Ok(())
}

#[test]
fn returning_with_a_kept_picture_previews_the_background_that_will_be_saved() -> Checked {
    use Act::{Follow, Keep, LockFollows, Theme, Write};
    for after in [&[Follow][..], &[Keep, Theme(2), Theme(1)][..]] {
        let mut window = Window::new(false);
        for act in [Theme(4), Keep, Theme(1), Write, Write, Theme(3), Theme(1), LockFollows]
            .iter()
            .chain(after)
        {
            assert!(!window.act(act)?);
        }
        let preview = window.face();
        window.settle()?;
        assert_eq!(window.face(), preview);
        assert_eq!(
            window.state.latest().unwrap().selected_background(),
            Some("signal-feather.png")
        );
        assert!(!window.state.setup().keep);
    }
    Ok(())
}

#[test]
fn staying_on_the_same_unlisted_builtin_does_not_create_an_undo_step() -> Checked {
    use Act::{Keep, Theme, Write};
    for theme in [0, 1] {
        let mut window = Window::new(false);
        for act in [
            Theme(4),
            Keep,
            Theme(3),
            Write,
            Write,
            Keep,
            Theme(4),
            Keep,
            Theme(theme),
        ] {
            assert!(!window.act(&act)?);
        }
        assert!(window.state.queue.ahead.is_empty());
        let selected = Some("signal-feather.png");
        assert_eq!(window.state.selected_background().as_deref(), selected);
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.state.latest().unwrap().selected_background(), selected);
        assert!(window.state.setup().keep);
        window.act(&Act::Undo)?;
        window.settle()?;
        assert_eq!(window.state.saved().theme_id(), "harbor");
    }
    Ok(())
}

#[test]
fn releasing_a_builtin_unlisted_by_the_destination_follows_its_own_background() -> Checked {
    use Act::{Background, Keep, Theme, Write};
    let mut window = Window::new(false);
    for act in [
        Background(1),
        Theme(4),
        Keep,
        Theme(3),
        Write,
        Write,
        Write,
        Keep,
        Theme(4),
        Keep,
        Theme(2),
        Keep,
    ] {
        assert!(!window.act(&act)?);
    }
    let preview = window.face();
    window.settle()?;
    assert_eq!(window.state.error, None);
    assert_eq!(window.face(), preview);
    assert!(!window.state.setup().keep);
    assert_eq!(window.state.saved().theme_id(), "nord");
    assert_eq!(window.state.saved().background(), Some("signal-feather.png"));
    Ok(())
}

#[test]
fn releasing_a_builtin_listed_by_the_destination_remembers_its_name() -> Checked {
    use Act::{Follow, Keep, Theme, Write};
    for tail in [[Keep, Follow], [Theme(2), Theme(1)]] {
        let mut window = Window::new(false);
        for act in [
            Theme(4),
            Keep,
            Theme(3),
            Write,
            Write,
            Keep,
            Theme(4),
            Keep,
            Theme(1),
            Keep,
            Write,
        ]
        .iter()
        .chain(&tail)
        {
            assert!(!window.act(act)?);
        }
        let preview = window.face();
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!(window.face(), preview);
        assert!(!window.state.setup().keep);
        assert_eq!(window.state.saved().theme_id(), "nullkeel-light");
        assert_eq!(window.state.saved().background(), Some("signal-feather.png"));
    }
    Ok(())
}

#[test]
fn keeping_the_builtin_after_undoing_the_first_theme_preserves_the_preview() -> Checked {
    use Act::{Keep, Theme, Undo};
    let mut window = Window::new(true);
    for act in [Theme(0), Undo, Theme(4)] {
        assert!(!window.act(&act)?);
    }
    let shown = window.builtin().unwrap();
    assert!(!window.act(&Keep)?);
    assert_eq!(window.builtin(), Some(shown));
    window.settle()?;
    assert_eq!(window.state.error, None);
    let saved = window.disk().unwrap();
    assert_eq!(saved.choice().theme_id(), "zenith");
    assert!(saved.choice().wallpaper().keep);
    assert_eq!(saved.wallpaper_source(), None);
    assert_eq!(window.builtin(), Some(shown));
    Ok(())
}

#[test]
fn keeping_a_builtin_only_records_changes_to_the_picture() -> Checked {
    use Act::{Background, Follow, Keep, LockFollows, Theme, Undo, Write};
    for (tail, intermediate) in [
        (&[Follow, Theme(4), Write, Keep, Follow, Keep][..], 0),
        (&[Theme(3), Write, Background(0), Theme(4), Keep][..], 0),
        (
            &[Keep, Write, Theme(4), LockFollows, Keep, Undo, LockFollows, Keep][..],
            1,
        ),
    ] {
        let mut window = Window::new(false);
        for act in [Theme(4), Keep, Theme(1)].iter().chain(tail).chain(&[Theme(0)]) {
            assert!(!window.act(act)?);
        }
        assert_eq!(window.state.queue.ahead.len(), intermediate);
        let promised = (window.face(), window.builtin());
        window.settle()?;
        assert_eq!(window.state.error, None);
        assert_eq!((window.face(), window.builtin()), promised);
        assert!(window.state.setup().keep);
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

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
        let promised = (window.face(), window.builtin());
        window.settle()?;
        prop_assert_eq!(&window.state.error, &None);
        prop_assert_eq!((window.face(), window.builtin()), promised);
    }

    #[test]
    fn a_kept_builtin_survives_choices_at_each_stage_of_the_switch(
        destination in prop_oneof![Just(1_usize), Just(3_usize)],
        writes in 0_usize..=2,
        acts in proptest::collection::vec(prop_oneof![
            6 => (0_usize..THEMES.len()).prop_map(Act::Theme),
            3 => (0_usize..3).prop_map(Act::Background),
            4 => Just(Act::Keep),
            4 => Just(Act::Write),
            3 => Just(Act::Follow),
            2 => Just(Act::LockFollows),
            1 => Just(Act::Release),
            2 => Just(Act::Undo),
            3 => quiet_act(),
        ], 1..16),
    ) {
        use Act::{Keep, Theme, Write};
        let mut window = Window::new(false);
        for act in [Theme(4), Keep, Theme(destination)].iter().chain(std::iter::repeat_n(&Write, writes)).chain(&acts) {
            if window.act(act)? {
                break;
            }
        }
        let promised = (window.face(), window.builtin());
        window.settle()?;
        prop_assert_eq!(&window.state.error, &None);
        prop_assert_eq!((window.face(), window.builtin()), promised);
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
