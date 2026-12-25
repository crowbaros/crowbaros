// SPDX-License-Identifier: MIT

use super::{Desk, keys, pick, read, tree};
use crate::{
    Open,
    ui::{Action, Studio, library::RowId, session::Session, sidebar, work::Proceed},
};
use crowbar_actions::appearance::{
    self, AppearanceChange, WallpaperAddArgs, WallpaperChange, apply,
    library::{WorkingTheme, delete_theme, open_theme, restore_theme, save_theme},
};
use crowbar_theme::{
    ThemeColors,
    extract::Study,
    store::SavedAppearance,
    wallpaper::{Plain, SetupEdits, Source},
};
use gpui::{
    Entity, TestAppContext, VisualTestContext,
    proptest::{collection::vec, prelude::*, sample::select},
};

const THEMES: [&str; 3] = ["bay", "cove", "nord"];
const NAMES: [&str; 3] = ["Bay", "Cove", "Harbor"];

#[derive(Clone, Copy, Debug)]
enum Act {
    Open(usize),
    Blank,
    Made(&'static str),
    Mood(Study),
    Tone,
    Name(&'static str),
    Picture(usize),
    Undo,
    UndoAll,
    Redo,
    Revert,
    Save,
    Apply,
    Copy,
    Change(&'static str, u32, bool),
    Delete(&'static str, bool),
    DeleteEdited,
    Restore(&'static str, bool),
    RestoreHere(usize),
    DeleteHere,
    Discard,
    Reload,
    Tab(usize),
    Close,
    Settings(usize, bool),
    Pin(bool),
    Release(bool),
    Plain(Plain, bool),
    Own(bool),
    Keep(bool, bool),
    Applied(&'static str, bool),
    Trip(bool),
    ChosenThenChanged(usize, u32),
    Chooser(usize),
}

fn noticed() -> impl Strategy<Value = bool> {
    any::<u8>().prop_map(|byte| byte > 50)
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        6 => (0..8_usize).prop_map(Act::Open),
        1 => Just(Act::Blank),
        3 => select(NAMES.to_vec()).prop_map(Act::Made),
        4 => select(Study::ALL.to_vec()).prop_map(Act::Mood),
        2 => Just(Act::Tone),
        2 => select(NAMES.to_vec()).prop_map(Act::Name),
        3 => (0..3_usize).prop_map(Act::Picture),
        5 => Just(Act::Undo),
        3 => Just(Act::UndoAll),
        2 => Just(Act::Redo),
        3 => Just(Act::Revert),
        3 => Just(Act::Save),
        1 => Just(Act::Apply),
        2 => Just(Act::Copy),
        3 => (select(THEMES.to_vec()), any::<u32>(), noticed()).prop_map(|(id, seed, noticed)| Act::Change(id, seed, noticed)),
        4 => (select(THEMES.to_vec()), noticed()).prop_map(|(id, noticed)| Act::Delete(id, noticed)),
        3 => Just(Act::DeleteEdited),
        2 => (select(THEMES.to_vec()), noticed()).prop_map(|(id, noticed)| Act::Restore(id, noticed)),
        2 => (0..2_usize).prop_map(Act::RestoreHere),
        1 => Just(Act::DeleteHere),
        1 => Just(Act::Discard),
        4 => Just(Act::Reload),
        1 => (1..9_usize).prop_map(Act::Tab),
        1 => Just(Act::Close),
        8 => (0..3_usize, noticed()).prop_map(|(index, noticed)| Act::Settings(index, noticed)),
        1 => noticed().prop_map(Act::Pin),
        1 => noticed().prop_map(Act::Release),
        2 => (select(Plain::ALL.to_vec()), noticed()).prop_map(|(kind, noticed)| Act::Plain(kind, noticed)),
        2 => noticed().prop_map(Act::Own),
        1 => (any::<bool>(), noticed()).prop_map(|(keep, noticed)| Act::Keep(keep, noticed)),
        2 => (select(THEMES.to_vec()), noticed()).prop_map(|(id, noticed)| Act::Applied(id, noticed)),
        1 => noticed().prop_map(Act::Trip),
        2 => (0..3_usize, any::<u32>()).prop_map(|(index, seed)| Act::ChosenThenChanged(index, seed)),
        2 => (0..8_usize).prop_map(Act::Chooser),
    ]
}

fn beside_settings() -> impl Strategy<Value = Act> {
    prop_oneof![
        3 => select(Study::ALL.to_vec()).prop_map(Act::Mood),
        3 => (0..3_usize, noticed()).prop_map(|(index, noticed)| Act::Settings(index, noticed)),
        2 => Just(Act::Undo),
        1 => Just(Act::UndoAll),
        1 => Just(Act::Redo),
        1 => Just(Act::Revert),
        1 => Just(Act::Save),
        3 => (0..3_usize).prop_map(Act::Picture),
        1 => Just(Act::Reload),
        1 => (select(Plain::ALL.to_vec()), noticed()).prop_map(|(kind, noticed)| Act::Plain(kind, noticed)),
        1 => noticed().prop_map(Act::Own),
        1 => noticed().prop_map(Act::Trip),
        1 => Just(Act::Copy),
    ]
}

impl Act {
    fn leaves_the_open_theme_alone(self) -> bool {
        matches!(
            self,
            Self::Open(_)
                | Self::Blank
                | Self::Made(_)
                | Self::Change(..)
                | Self::Delete(..)
                | Self::DeleteEdited
                | Self::Restore(..)
                | Self::RestoreHere(_)
                | Self::Reload
                | Self::Tab(_)
                | Self::Close
                | Self::Settings(..)
                | Self::Pin(_)
                | Self::Release(_)
                | Self::Plain(..)
                | Self::Own(_)
                | Self::Keep(..)
                | Self::Applied(..)
                | Self::Trip(_)
                | Self::Chooser(_)
        )
    }
}

#[derive(Clone)]
struct Work {
    theme: WorkingTheme,
    colors: ThemeColors,
    steps: [Vec<WorkingTheme>; 2],
}

impl Work {
    fn of(session: &Session) -> Self {
        Self {
            theme: session.theme.clone(),
            colors: session.theme.colors(),
            steps: session.trail(),
        }
    }

    fn following(mut self, desktop: &SavedAppearance) -> Self {
        self.theme.follow_wallpaper(desktop);
        for steps in &mut self.steps {
            steps.iter_mut().for_each(|step| step.follow_wallpaper(desktop));
            steps.dedup_by(|step, earlier| step.same_as(earlier));
            steps.pop_if(|step| step.same_as(&self.theme));
        }
        self
    }

    fn copied(mut self) -> Self {
        self.theme = self.theme.duplicate();
        let base = &self.theme;
        let steps = self.steps.iter_mut().flatten();
        steps.for_each(|step| *step = base.returned_to(step));
        self
    }

    fn is(&self, other: &Self) -> bool {
        let same = |(mine, theirs): (&Vec<WorkingTheme>, &Vec<WorkingTheme>)| {
            mine.len() == theirs.len() && mine.iter().zip(theirs).all(|(a, b)| a.same_as(b))
        };
        self.colors == other.colors && self.steps.iter().zip(&other.steps).all(same)
    }

    fn needs_nothing(&self) -> bool {
        self.steps[1].is_empty() && self.theme.unchanged()
    }
}

fn sessions(s: &Studio) -> impl Iterator<Item = &Session> {
    s.session.iter().chain(&s.kept)
}

fn waiting(s: &Studio) -> Vec<Work> {
    s.kept
        .iter()
        .filter(|session| session.holds_steps())
        .map(Work::of)
        .collect()
}

fn do_act(studio: &Entity<Studio>, cx: &mut VisualTestContext, action: Action) {
    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(action, w, cx)));
    cx.run_until_parked();
}

fn set_wallpaper(desk: &Desk, wallpaper: WallpaperChange) -> Result<(), crowbar_actions::ActionError> {
    let change = AppearanceChange {
        wallpaper: Some(wallpaper),
        ..Default::default()
    };
    apply(&desk.paths, &change).map(drop)
}

fn set_keep(desk: &Desk, keep: bool) -> Result<(), crowbar_actions::ActionError> {
    let setup = SetupEdits {
        keep: Some(keep),
        ..Default::default()
    };
    let change = AppearanceChange {
        setup,
        ..Default::default()
    };
    apply(&desk.paths, &change).map(drop)
}

fn set_theme(desk: &Desk, id: &str) -> Result<(), crowbar_actions::ActionError> {
    let change = AppearanceChange {
        theme: Some(id.into()),
        ..Default::default()
    };
    apply(&desk.paths, &change).map(drop)
}

fn elsewhere(desk: &Desk, act: Act) {
    let _ = match act {
        Act::Change(id, seed, _) => open_theme(&desk.paths, id).and_then(|mut theme| {
            theme.name = format!("{id} {}", seed % 1000);
            save_theme(&desk.paths, &theme).map(drop)
        }),
        Act::Delete(id, _) => open_theme(&desk.paths, id)
            .and_then(|theme| delete_theme(&desk.paths, id, &theme.version().unwrap()).map(drop)),
        Act::Restore(id, _) => restore_theme(&desk.paths, id).map(drop),
        Act::Settings(index, _) => {
            let applied = desk.store.display_appearance().unwrap();
            let listed = desk.store.get_theme(applied.theme_id()).map(|theme| theme.backgrounds);
            match listed.and_then(|listed| listed.get(index).cloned()) {
                Some(name) => set_wallpaper(desk, WallpaperChange::Background(name)),
                None => Ok(()),
            }
        }
        Act::Pin(_) => appearance::load_for_edit(&desk.paths).and_then(|(revision, _)| {
            appearance::set_personal_wallpaper(&desk.paths, &revision, (1, 1), 1, 1, &[7; 4]).map(drop)
        }),
        Act::Release(_) => set_wallpaper(desk, WallpaperChange::Follow),
        Act::Plain(kind, _) => set_wallpaper(desk, WallpaperChange::Plain(kind)),
        Act::Own(_) => {
            let path = desk.picture("own.png", [200, 40, 90]);
            appearance::add_wallpaper(&desk.paths, &WallpaperAddArgs { path, generated: false })
                .and_then(|source| set_wallpaper(desk, WallpaperChange::Picture(source)))
        }
        Act::Keep(keep, _) => set_keep(desk, keep),
        Act::Applied(id, _) => set_theme(desk, id),
        Act::Trip(_) => {
            let home = desk.store.display_appearance().unwrap().theme_id().to_owned();
            let away = THEMES.iter().find(|id| **id != home).unwrap();
            set_keep(desk, true)
                .and_then(|()| set_theme(desk, away))
                .and_then(|()| set_theme(desk, &home))
                .and_then(|()| set_keep(desk, false))
        }
        _ => Ok(()),
    };
}

fn perform(desk: &Desk, studio: &Entity<Studio>, cx: &mut VisualTestContext, act: Act) {
    match act {
        Act::Open(index) => {
            do_act(studio, cx, Action::Hidden(false));
            let rows = read(studio, cx, sidebar::rows);
            let dots: Vec<_> = rows.iter().filter(|row| row.unsaved).collect();
            let known: Vec<_> = rows
                .iter()
                .filter(|row| matches!(&row.id, RowId::Theme(id) if THEMES.contains(&id.as_str())))
                .collect();
            let row = dots.get(index).or_else(|| known.get(index % known.len().max(1)));
            let Some(row) = row else { return };
            do_act(studio, cx, Action::Choose(row.id.clone()));
            read(studio, cx, |s| {
                let Some(session) = &s.session else { return };
                if row.unsaved {
                    assert_eq!(RowId::of(session), row.id);
                    assert!(session.holds_work());
                    assert_eq!(session.theme.colors(), row.colors);
                }
            });
        }
        Act::Blank => do_act(studio, cx, Action::Blank),
        Act::Made(name) => {
            let lost = |name: &&&str| {
                read(studio, cx, |s| {
                    let id = name.to_lowercase();
                    let theirs = |session: &Session| session.theme.id() == Some(id.as_str());
                    s.library.entry(&id).is_none() && sessions(s).any(theirs)
                })
            };
            let name = NAMES.iter().find(lost).copied().unwrap_or(name);
            for act in [Act::Blank, Act::Name(name), Act::Save] {
                perform(desk, studio, cx, act);
            }
        }
        Act::Mood(study) => do_act(studio, cx, Action::Mood(study)),
        Act::Tone => keys(cx, "ctrl-l"),
        Act::Name(name) => {
            cx.update(|w, cx| {
                studio.update(cx, |s, cx| s.edit(None, |theme| theme.name = name.into(), w, cx));
            });
            cx.run_until_parked();
        }
        Act::Picture(index) => {
            if read(studio, cx, |s| {
                s.theme().is_some_and(|theme| index < theme.pictures().len())
            }) {
                do_act(studio, cx, Action::ShowPicture(index));
            }
        }
        Act::UndoAll => {
            while read(studio, cx, |s| {
                s.session.as_ref().is_some_and(|session| session.can_step(true))
            }) {
                do_act(studio, cx, Action::Undo);
            }
        }
        Act::Undo | Act::Redo => {
            let steps = |cx: &mut VisualTestContext| read(studio, cx, |s| s.session.as_ref().map(Session::steps));
            let (before, followed) = (steps(cx), read(studio, cx, Studio::superseded));
            do_act(
                studio,
                cx,
                if matches!(act, Act::Undo) {
                    Action::Undo
                } else {
                    Action::Redo
                },
            );
            let expected = before.map(|(undo, redo)| match act {
                Act::Undo if undo > 0 => (undo - 1, redo + 1),
                Act::Redo if redo > 0 => (undo + 1, redo - 1),
                _ => (undo, redo),
            });
            let clean = read(studio, cx, |s| !s.session.as_ref().is_some_and(Session::holds_steps));
            assert!(steps(cx) == expected || followed && clean);
        }
        Act::Revert => {
            let open = |cx: &mut VisualTestContext| read(studio, cx, |s| s.session.as_ref().map(RowId::of));
            let before = open(cx);
            do_act(studio, cx, Action::Revert);
            do_act(studio, cx, Action::Keep);
            let same = open(cx) == before;
            read(studio, cx, |s| {
                assert!(!same || s.session.as_ref().is_none_or(Session::is_new) || !s.dirty());
            });
        }
        Act::Save => do_act(studio, cx, Action::Save),
        Act::Apply => do_act(studio, cx, Action::Apply),
        Act::Copy => do_act(studio, cx, Action::Duplicate),
        Act::Change(.., noticed)
        | Act::Delete(_, noticed)
        | Act::Restore(_, noticed)
        | Act::Settings(_, noticed)
        | Act::Pin(noticed)
        | Act::Release(noticed)
        | Act::Plain(_, noticed)
        | Act::Own(noticed)
        | Act::Keep(_, noticed)
        | Act::Applied(_, noticed)
        | Act::Trip(noticed) => {
            elsewhere(desk, act);
            if noticed {
                keys(cx, "ctrl-r");
            }
        }
        Act::ChosenThenChanged(index, seed) => {
            let free = |s: &Studio| {
                let holds = |session: &Session| session.theme.id() == Some("bay") && session.holds_steps();
                s.library.entry("bay").is_some() && !sessions(s).any(holds)
            };
            if read(studio, cx, free) {
                do_act(studio, cx, Action::Hidden(false));
                do_act(studio, cx, Action::Choose(RowId::Theme("bay".into())));
                perform(desk, studio, cx, Act::Picture(index));
                perform(desk, studio, cx, Act::Change("bay", seed, true));
            }
        }
        Act::Chooser(index) => {
            do_act(studio, cx, Action::Hidden(false));
            let rows = read(studio, cx, sidebar::rows);
            let row = rows[index % rows.len()].id.clone();
            cx.update(|w, cx| {
                studio.update(cx, |s, cx| {
                    s.execute(Action::Choose(row), w, cx);
                    s.execute(Action::FromImage, w, cx);
                });
            });
            cx.run_until_parked();
            pick(cx, None);
        }
        Act::DeleteEdited => {
            let edited = |id: &&&str| {
                let theirs = |session: &Session| session.theme.id() == Some(id) && session.holds_steps();
                read(studio, cx, |s| sessions(s).any(theirs))
            };
            if let Some(id) = THEMES.iter().find(edited) {
                perform(desk, studio, cx, Act::Delete(id, true));
            }
        }
        Act::RestoreHere(index) => {
            let hidden = |id: &&&str| read(studio, cx, |s| s.library.hidden_name(id).is_some());
            let Some(id) = THEMES.iter().filter(hidden).nth(index).copied() else {
                return;
            };
            do_act(studio, cx, Action::Hidden(true));
            do_act(studio, cx, Action::Choose(RowId::Theme(id.into())));
        }
        Act::DeleteHere | Act::Discard => {
            let action = if matches!(act, Act::Discard) {
                Action::Latest
            } else {
                Action::Delete
            };
            do_act(studio, cx, action);
            do_act(studio, cx, Action::Confirm);
        }
        Act::Reload => keys(cx, "ctrl-r"),
        Act::Tab(count) => (0..count).for_each(|_| keys(cx, "tab")),
        Act::Close => {
            let names = read(studio, cx, Studio::unsaved);
            if !names.is_empty() {
                do_act(studio, cx, Action::Close);
                read(studio, cx, |s| {
                    assert!(matches!(
                        s.question.as_ref().map(|question| &question.proceed),
                        Some(Proceed::Close)
                    ));
                });
                do_act(studio, cx, Action::Keep);
            }
        }
    }
}

fn check(studio: &Entity<Studio>, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.focus.contains_focused(w, cx), "the keyboard is nowhere");
        assert!(s.question.is_none() && s.menu.is_none() && s.page.is_none());
        assert!(s.session.is_some() && !s.opening(), "no theme can be edited");
        for session in sessions(s) {
            assert!(!session.loading, "a theme never finished opening");
            assert!(
                session.is_new() || session.dirty() != session.theme.unchanged(),
                "the unsaved mark is wrong"
            );
            let theme = &session.theme;
            let desktop = s.saved.as_ref().unwrap();
            assert!(
                theme.selected().is_some() || theme.pictures().is_empty() || theme.leaves_wallpaper(desktop),
                "no wallpaper is selected though applying shows one"
            );
            if let Some(Source::Theme { id, file }) = &desktop.wallpaper().source
                && id == desktop.theme_id()
                && theme.id() == Some(id)
            {
                let of_theme = s
                    .library
                    .entry(id)
                    .is_some_and(|entry| entry.theme.backgrounds.contains(file));
                assert!(!of_theme, "a picture of the theme passes for one from elsewhere");
            }
        }
        let mut ids: Vec<_> = sessions(s).filter_map(|session| session.theme.id()).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "two sessions hold one theme");
        let mut unsaved: Vec<_> = sessions(s)
            .filter(|session| session.holds_work())
            .map(|session| (RowId::of(session), session.title()))
            .collect();
        assert_eq!(s.unsaved().len(), unsaved.len());
        if !s.library.shows_hidden {
            let rows = sidebar::rows(s);
            let mut dots: Vec<_> = rows
                .iter()
                .filter(|row| row.unsaved)
                .map(|row| (row.id.clone(), row.name.clone()))
                .collect();
            let order = |entry: &(RowId, String)| format!("{entry:?}");
            unsaved.sort_by_key(order);
            dots.sort_by_key(order);
            assert_eq!(dots, unsaved);
            for session in sessions(s).filter(|session| session.holds_steps()) {
                let place = |row: &&crate::ui::library::Row| row.id == RowId::of(session);
                assert_eq!(rows.iter().filter(place).count(), 1, "{:?}", RowId::of(session));
            }
        }
    });
}

#[gpui::property_test(config = ProptestConfig { cases: 16, max_shrink_iters: 200, failure_persistence: None, ..Default::default() })]
fn no_work_is_lost_hidden_or_doubled_and_the_keyboard_stays_whatever_happens(
    #[strategy = prop_oneof![2 => vec(act(), 1..30), 1 => vec(beside_settings(), 1..30)]] acts: Vec<Act>,
    cx: &mut TestAppContext,
) {
    play(acts, cx);
}

fn play(acts: Vec<Act>, cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let desk = Desk::new();
    let pictures = [
        ("sea.png", [20, 176, 200]),
        ("dune.png", [192, 120, 60]),
        ("fern.png", [20, 120, 40]),
    ];
    desk.save("Bay", &pictures.map(|(name, color)| desk.picture(name, color)));
    desk.save("Cove", &[]);
    let bay = AppearanceChange {
        theme: Some("bay".into()),
        wallpaper: Some(WallpaperChange::Background("sea.png".into())),
        ..Default::default()
    };
    apply(&desk.paths, &bay).unwrap();
    let (studio, cx) = desk.launch(cx, Some(Open::Theme("bay".into())));
    check(&studio, cx);
    let (mut chose, mut saved) = (false, false);
    for act in acts {
        let open = |cx: &mut VisualTestContext| {
            read(&studio, cx, |s| {
                s.session.as_ref().filter(|session| session.holds_steps()).map(Work::of)
            })
        };
        let mut expected = read(&studio, cx, waiting);
        if act.leaves_the_open_theme_alone() {
            expected.extend(open(cx));
        }
        perform(&desk, &studio, cx, act);
        check(&studio, cx);
        chose |= matches!(act, Act::Picture(_) | Act::ChosenThenChanged(..));
        saved |= matches!(act, Act::Save | Act::Apply | Act::Made(_));
        read(&studio, cx, |s| {
            assert!(
                chose || !sessions(s).any(|session| session.theme.chose_wallpaper()),
                "a wallpaper nobody chose here is selected"
            );
            let edited = s
                .session
                .as_ref()
                .is_some_and(|session| !session.is_new() && session.dirty());
            assert!(
                saved || !matches!(act, Act::UndoAll) || !edited,
                "undoing every edit leaves one"
            );
        });
        let desktop = desk.store.display_appearance().unwrap();
        let mut found: Vec<_> = read(&studio, cx, |s| sessions(s).map(Work::of).collect::<Vec<_>>())
            .into_iter()
            .map(|work| work.following(&desktop))
            .collect();
        for work in expected {
            let copy = work.clone().copied().following(&desktop);
            let work = work.following(&desktop);
            let same = |other: &Work| other.is(&work) || (other.theme.id().is_none() && other.is(&copy));
            if let Some(at) = found.iter().position(same) {
                found.swap_remove(at);
            } else {
                assert!(work.needs_nothing(), "{act:?} lost work");
            }
        }
    }
    tree(cx);
}

#[gpui::test]
fn a_theme_opened_after_an_unseen_change_of_the_desktop_shows_what_applying_it_would(cx: &mut TestAppContext) {
    for wallpaper in [Act::Plain(Plain::Solid, false), Act::Own(false)] {
        play(vec![Act::Open(1), wallpaper, Act::Open(0), Act::Save, Act::Reload], cx);
    }
}

#[gpui::test]
fn reverting_a_theme_deleted_elsewhere_goes_on_with_the_edits_of_another(cx: &mut TestAppContext) {
    let nord = Act::Mood(Study::Natural);
    play(
        vec![
            Act::DeleteHere,
            nord,
            Act::Open(1),
            Act::Mood(Study::Muted),
            Act::DeleteEdited,
            Act::Revert,
        ],
        cx,
    );
}

#[gpui::test]
fn edits_of_a_deleted_theme_keep_their_steps_when_a_new_one_is_applied_under_its_name(cx: &mut TestAppContext) {
    for wallpaper in [Act::Tone, Act::Own(true), Act::Plain(Plain::Gradient, true)] {
        play(
            vec![wallpaper, Act::Tone, Act::Made("Bay"), Act::DeleteEdited, Act::Apply],
            cx,
        );
    }
}

#[gpui::test]
fn deleting_a_theme_opens_one_that_is_still_there(cx: &mut TestAppContext) {
    play(
        vec![Act::Made("Harbor"), Act::Delete("cove", false), Act::DeleteHere],
        cx,
    );
}
