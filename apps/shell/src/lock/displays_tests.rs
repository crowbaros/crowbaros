// SPDX-License-Identifier: MIT
use super::{
    Answer, KeyboardInteractivity, LockScreen, answered, cover_the_rest_later, follow_displays, once_nothing_is_lost,
    prepare, screens, set_lock_screen, sign_in_screen,
};
use crate::{
    apply_appearance,
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
    theme_catalog::{Recovery, Update, fallback},
    unlock::UnlockClient,
    wallpaper::{CustomWallpaper, RenderedWallpaper},
};
use crowbar_theme::{
    lock_screen::{LockScreenLayout, LockWallpaper},
    wallpaper::{Dim, Info, Origin, Plain, PlainWallpaper},
};
use gpui::{
    AppContext, Bounds, Capslock, DevicePixels, DisplayId, Entity, EntityId, HeadlessAppContext, Modifiers,
    ModifiersChangedEvent, MouseButton, NoopTextSystem, Size, TestAppContext, VisualTestContext, WindowHandle,
    WindowOptions, point, px, size,
};
use proptest::prelude::*;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

mod idle;

const FIRST: u64 = 1;
const WHOLE: Size<gpui::Pixels> = size(px(1280.), px(800.));
const PLACE: gpui::Point<gpui::Pixels> = point(px(9.), px(9.));

fn display(id: u64) -> DisplayId {
    DisplayId::new(id)
}

fn number(display: DisplayId) -> u64 {
    display.into()
}

struct Desk<'a> {
    model: Entity<Model>,
    cx: &'a mut TestAppContext,
}

impl<'a> Desk<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let model = test_model(LauncherClient::default(), cx);
        model.update(cx, |m, _| {
            m.unlock_client = UnlockClient::with_socket("unused.sock".into());
        });
        cx.update(crate::ui::bind_keys);
        Self { model, cx }
    }

    fn plug(&self, id: u64) {
        self.cx.simulate_display_added(display(id), None);
        self.cx.run_until_parked();
    }

    fn unplug(&self, id: u64) {
        self.cx.simulate_display_removed(display(id));
        self.cx.run_until_parked();
    }

    fn lock(&mut self, locked: bool) {
        self.cx.update(|cx| set_lock_screen(&self.model, locked, cx));
        self.cx.run_until_parked();
    }

    fn screens(&mut self) -> Vec<(u64, WindowHandle<LockScreen>)> {
        let mut found: Vec<_> = self
            .cx
            .update(|cx| screens(cx))
            .into_iter()
            .map(|(display, screen)| (number(display), screen))
            .collect();
        found.sort_by_key(|(display, _)| *display);
        found
    }

    fn view(&self, screen: WindowHandle<LockScreen>) -> VisualTestContext {
        let mut view = VisualTestContext::from_window(screen.into(), self.cx);
        if view.update(|window, _| window.viewport_size()) != WHOLE {
            view.simulate_resize(WHOLE);
        }
        view.run_until_parked();
        view
    }

    fn on(&mut self, id: u64) -> VisualTestContext {
        let (_, screen) = self.screens().into_iter().find(|(display, _)| *display == id).unwrap();
        self.view(screen)
    }

    fn with_keyboard(&mut self) -> Vec<u64> {
        let screens = self.screens();
        screens
            .into_iter()
            .filter(|(_, screen)| {
                let asks = screen
                    .update(self.cx, |_, window, _| window.layer_keyboard_interactivity())
                    .unwrap();
                asks == Some(KeyboardInteractivity::Exclusive)
            })
            .map(|(display, _)| display)
            .collect()
    }

    fn with_controls(&mut self) -> Vec<u64> {
        let screens = self.screens();
        screens
            .into_iter()
            .filter(|(_, screen)| {
                let mut view = self.view(*screen);
                let parts = ["Sign-in card", "Password field", "Unlock", "Sign-in status"];
                let shown = parts.map(|part| view.debug_bounds(part).is_some());
                assert!(shown.iter().all(|part| *part == shown[0]), "{shown:?}");
                shown[0]
            })
            .map(|(display, _)| display)
            .collect()
    }

    fn click(&mut self, id: u64, button: MouseButton) {
        let mut view = self.on(id);
        view.simulate_mouse_down(PLACE, button, Modifiers::default());
        view.simulate_mouse_up(PLACE, button, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        let with_keyboard = self.with_keyboard();
        let [display] = with_keyboard[..] else {
            panic!("{with_keyboard:?} have the keyboard");
        };
        self.on(display).simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn leave(&mut self) -> Rc<Cell<usize>> {
        let left = Rc::new(Cell::new(0));
        let leaves = left.clone();
        self.cx
            .update(|cx| once_nothing_is_lost(&self.model, move |_| leaves.set(leaves.get() + 1), cx));
        self.cx.run_until_parked();
        left
    }

    fn session(&self) -> EntityId {
        self.model
            .read_with(self.cx, |m, _| m.lock.as_ref().unwrap().entity_id())
    }

    fn answer(&mut self, asked_by: EntityId, result: Result<(), String>) {
        self.cx
            .update(|cx| answered(&self.model, Answer { asked_by, result }, cx));
        self.cx.run_until_parked();
    }

    fn state(&self) -> (String, bool, Option<String>) {
        self.model.read_with(self.cx, |m, cx| {
            let session = m.lock.as_ref().unwrap().read(cx);
            (
                session.password().to_owned(),
                session.busy(),
                session.error().map(str::to_owned),
            )
        })
    }
}

fn wrong() -> Result<(), String> {
    Err("Wrong password".into())
}

#[gpui::test]
fn every_display_is_covered_and_only_the_primary_one_signs_in(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.plug(9);
    desk.lock(true);
    desk.keys("enter");
    let covered: Vec<_> = desk.screens().iter().map(|(display, _)| *display).collect();
    assert_eq!(covered, [1, 7, 9]);
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![1], vec![1]));
    desk.lock(false);
    assert!(desk.screens().is_empty());
}

#[gpui::test]
fn sign_in_starts_on_the_display_with_the_bar(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    let options = WindowOptions {
        display_id: Some(display(7)),
        ..WindowOptions::default()
    };
    let bar = desk
        .cx
        .update(|cx| cx.open_window(options, |_, cx| cx.new(|_| gpui::Empty)))
        .unwrap();
    desk.model.update(desk.cx, |m, _| m.bar = Some(bar.into()));
    desk.lock(true);
    desk.keys("enter");
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![7], vec![7]));
    desk.click(1, MouseButton::Left);
    desk.unplug(1);
    assert_eq!(desk.with_keyboard(), [7]);
}

#[gpui::test]
fn a_click_moves_sign_in_with_all_that_was_typed_and_said(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.lock(true);
    desk.keys("enter");
    desk.keys("a b");
    for (from, to, button) in [
        (1, 7, MouseButton::Left),
        (7, 1, MouseButton::Right),
        (1, 7, MouseButton::Middle),
    ] {
        assert_eq!(desk.with_controls(), [from]);
        desk.click(to, button);
        assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![to], vec![to]));
        desk.click(to, button);
        assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![to], vec![to]));
        assert_eq!(desk.state(), ("ab".into(), false, None));
    }
    desk.keys("c enter");
    assert_eq!(desk.state(), (String::new(), true, None));
    desk.click(1, MouseButton::Left);
    let asked_by = desk.session();
    desk.answer(asked_by, wrong());
    desk.click(7, MouseButton::Left);
    assert_eq!(desk.state(), (String::new(), false, Some("Wrong password".into())));
    let tree = crowbar_ui::assert_window_tree(&mut desk.on(7));
    assert!(tree.find(gpui::Role::Alert, "Wrong password").is_some());
}

#[gpui::test]
fn caps_lock_goes_along_to_the_next_display(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.lock(true);
    desk.on(1).simulate_event(ModifiersChangedEvent {
        modifiers: Modifiers::default(),
        capslock: Capslock { on: true },
    });
    desk.click(7, MouseButton::Left);
    assert!(desk.on(7).debug_bounds("Caps Lock").is_some());
}

#[gpui::test]
fn sign_in_shows_on_a_display_that_opens_as_caps_lock_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.lock(true);
    desk.keys("enter");
    let model = desk.model.clone();
    desk.cx.update(|cx| {
        for (_, screen) in screens(cx) {
            screen.update(cx, |_, window, _| window.remove_window()).unwrap();
        }
        let session = model.read(cx).lock.clone().unwrap();
        session.update(cx, |session, cx| {
            session.show_on(None, cx);
            session.caps_lock_is(true, cx);
        });
    });
    desk.cx.update(|cx| follow_displays(&model, cx));
    desk.cx.run_until_parked();
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![1], vec![1]));
}

#[gpui::test]
fn a_press_that_moves_sign_in_presses_nothing_that_comes_up_under_it(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.lock(true);
    desk.keys("enter");
    desk.keys("a");
    let button = desk.on(1).debug_bounds("Unlock").unwrap().center();
    let mut view = desk.on(7);
    view.simulate_mouse_down(button, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    assert!(view.debug_bounds("Unlock").unwrap().contains(&button));
    view.simulate_mouse_up(button, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    assert_eq!(desk.state(), ("a".into(), false, None));
    desk.on(7).simulate_click(button, Modifiers::default());
    assert_eq!(desk.state(), (String::new(), true, None));
}

#[gpui::test]
fn another_display_takes_over_when_the_one_that_signs_in_goes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.lock(true);
    desk.keys("enter");
    let kept = desk.screens()[1].1;
    desk.keys("a b enter");
    desk.unplug(1);
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![7], vec![7]));
    assert_eq!(desk.screens(), [(7, kept)]);
    assert_eq!(desk.state(), (String::new(), true, None));
    let asked_by = desk.session();
    desk.answer(asked_by, wrong());
    desk.keys("c");
    desk.unplug(7);
    assert!(desk.screens().is_empty());
    desk.plug(9);
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![9], vec![9]));
    assert_eq!(desk.state(), ("c".into(), false, None));
    desk.plug(1);
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![9], vec![9]));
}

#[gpui::test]
fn a_late_answer_says_nothing_to_the_next_lock_screen(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.lock(true);
    desk.keys("enter a enter");
    let late = desk.session();
    desk.lock(false);
    desk.answer(late, wrong());
    desk.lock(true);
    desk.keys("enter b enter");
    for result in [wrong(), Ok(())] {
        desk.answer(late, result);
        assert_eq!(desk.state(), (String::new(), true, None));
    }
}

#[gpui::test]
fn a_shell_that_has_to_go_loses_nothing_and_shows_the_lock_screen_while_it_can(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.lock(true);
    desk.keys("enter");
    let left = desk.leave();
    desk.unplug(1);
    assert_eq!((left.get(), desk.with_controls()), (0, vec![7]));
    desk.keys("a");
    desk.unplug(7);
    desk.plug(9);
    assert_eq!((left.get(), desk.state().0), (0, "a".to_owned()));
    desk.keys("enter");
    desk.unplug(9);
    assert_eq!((left.get(), desk.state().1), (0, true));
    let asked_by = desk.session();
    desk.answer(asked_by, wrong());
    assert_eq!(left.get(), 1);
}

#[gpui::test]
fn a_shell_that_has_to_go_goes_while_no_display_shows_it(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let left = desk.leave();
    assert_eq!(left.get(), 1);
    for told_first in [true, false] {
        desk.lock(true);
        let left = if told_first {
            let left = desk.leave();
            assert_eq!(left.get(), 0);
            desk.unplug(1);
            left
        } else {
            desk.unplug(1);
            desk.leave()
        };
        assert_eq!(left.get(), 1);
        assert!(desk.screens().is_empty());
        desk.plug(1);
    }
    desk.lock(true);
    let left = desk.leave();
    desk.lock(false);
    assert_eq!(left.get(), 1);
}

#[test]
fn a_lock_screen_that_opens_on_no_display_is_not_taken_for_one_that_shows() {
    let fails = Rc::new(Cell::new(false));
    let failing = fails.clone();
    let mut cx = HeadlessAppContext::with_platform(Arc::new(NoopTextSystem::new()), Arc::new(()), move || {
        anyhow::ensure!(!failing.get(), "the GPU is not ready");
        Ok(None)
    });
    let model = test_model(LauncherClient::default(), &mut cx);
    let lock = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| set_lock_screen(&model, true, cx));
        cx.run_until_parked();
        cx.update(|cx| (model.read(cx).lock.is_some(), screens(cx).len()))
    };
    assert_eq!(lock(&mut cx), (true, 1));
    let left = Rc::new(Cell::new(0));
    let leaves = left.clone();
    cx.update(|cx| once_nothing_is_lost(&model, move |_| leaves.set(leaves.get() + 1), cx));
    cx.update(|cx| {
        for (_, screen) in screens(cx) {
            screen.update(cx, |_, window, _| window.remove_window()).unwrap();
        }
    });
    assert_eq!(left.get(), 0);

    fails.set(true);
    cx.update(|cx| follow_displays(&model, cx));
    assert_eq!(left.get(), 1);
    fails.set(false);
    assert_eq!(lock(&mut cx), (true, 1));
}

#[test]
fn a_lock_screen_that_opens_on_no_display_is_tried_again_while_the_desktop_is_locked() {
    let fails = Rc::new(Cell::new(true));
    let failing = fails.clone();
    let mut cx = HeadlessAppContext::with_platform(Arc::new(NoopTextSystem::new()), Arc::new(()), move || {
        anyhow::ensure!(!failing.get(), "the GPU is not ready");
        Ok(None)
    });
    let model = test_model(LauncherClient::default(), &mut cx);
    let shown = |cx: &mut HeadlessAppContext| {
        cx.background_executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        cx.update(|cx| screens(cx).len())
    };
    for unlocked_meanwhile in [false, true] {
        fails.set(true);
        cx.update(|cx| set_lock_screen(&model, true, cx));
        assert_eq!((shown(&mut cx), shown(&mut cx)), (0, 0));
        if unlocked_meanwhile {
            cx.update(|cx| set_lock_screen(&model, false, cx));
        }
        fails.set(false);
        assert_eq!(shown(&mut cx), usize::from(!unlocked_meanwhile));
        cx.update(|cx| set_lock_screen(&model, false, cx));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn a_display_left_without_a_lock_screen_gets_one_and_sign_in_stays_where_it_is(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    for bare in [1, 7] {
        let shows = 8 - bare;
        desk.lock(true);
        desk.click(shows, MouseButton::Left);
        desk.keys("a b");
        let (_, screen) = desk.screens().into_iter().find(|(id, _)| *id == bare).unwrap();
        screen.update(desk.cx, |_, window, _| window.remove_window()).unwrap();
        let model = desk.model.clone();
        desk.cx.update(|cx| cover_the_rest_later(&model, cx));
        desk.cx.run_until_parked();
        assert_eq!(desk.screens().len(), 1);
        desk.cx.executor().advance_clock(Duration::from_secs(5));
        desk.cx.run_until_parked();
        assert_eq!(desk.screens().len(), 2);
        assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![shows], vec![shows]));
        let typed = desk
            .model
            .read_with(desk.cx, |m, cx| m.lock.as_ref().unwrap().read(cx).typed());
        assert_eq!(typed, 2);
        desk.lock(false);
    }
}

#[gpui::test]
fn sign_in_leaves_a_display_whose_lock_screen_opened_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.lock(true);
    desk.keys("enter");
    let (_, first) = desk.screens()[0];
    first.update(desk.cx, |_, window, _| window.remove_window()).unwrap();
    let model = desk.model.clone();
    desk.cx.update(|cx| follow_displays(&model, cx));
    desk.cx.run_until_parked();
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![1], vec![1]));
    desk.click(7, MouseButton::Left);
    assert_eq!((desk.with_keyboard(), desk.with_controls()), (vec![7], vec![7]));
}

#[gpui::test]
fn a_display_with_only_the_wallpaper_draws_nothing_new_for_a_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    desk.plug(9);
    desk.lock(true);
    desk.keys("enter");
    let screens = desk.screens();
    for (_, screen) in &screens {
        desk.view(*screen);
    }
    let mut seen = BTreeMap::new();
    let mut woken = |desk: &mut Desk| {
        let woken = screens.iter().filter(|(id, screen)| {
            let wakes = desk.cx.frame_wake_count((*screen).into());
            seen.insert(*id, wakes) != Some(wakes)
        });
        woken.map(|(id, _)| *id).collect::<Vec<_>>()
    };
    woken(&mut desk);
    assert!(woken(&mut desk).is_empty());
    desk.keys("a");
    assert_eq!(woken(&mut desk), [1]);
    desk.click(7, MouseButton::Left);
    assert_eq!(woken(&mut desk), [1, 7]);
    desk.keys("b enter");
    let asked_by = desk.session();
    desk.answer(asked_by, wrong());
    assert_eq!(woken(&mut desk), [7]);
}

fn picture(mark: u8) -> RenderedWallpaper {
    CustomWallpaper {
        info: Info {
            revision: format!("{mark:02x}").repeat(16),
            width: 32,
            height: 18,
            origin: Origin::Personal,
            reduced_from: None,
        },
        original: None,
        rgba: [mark, 40, 60, 255].repeat(32 * 18),
    }
    .into_render_image()
    .unwrap()
}

#[gpui::test]
fn every_display_draws_one_picture_at_its_own_size_and_is_ready_for_a_click(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    let pixels = |width, height| size(DevicePixels(width), DevicePixels(height));
    let sizes: [(u64, Size<DevicePixels>); 2] = [(1, pixels(1280, 800)), (7, pixels(2560, 1600))];
    let logical = Bounds::new(point(px(0.), px(0.)), WHOLE);
    for (id, pixels) in sizes {
        desk.cx
            .simulate_display_geometry_change(display(id), logical, Some(pixels));
    }
    let show = |desk: &mut Desk, picture: &RenderedWallpaper| {
        let mut update = fallback(true, None);
        update.saved.revision = desk.model.read_with(desk.cx, |m, _| m.appearance_revision) + 1;
        update.saved.lock_wallpaper = Some(picture.info.clone());
        update.saved.catalog.active.lock_screen.wallpaper = Some(LockWallpaper::default());
        update.lock_image = Some(picture.clone());
        let model = desk.model.clone();
        desk.cx.update(|cx| apply_appearance(&model, update, cx));
        desk.cx.run_until_parked();
    };
    let ready = |desk: &Desk| {
        sizes.map(|(_, pixels)| {
            let across = pixels.width.0 as f32;
            desk.model.read_with(desk.cx, |m, _| {
                let wallpaper = &m.lock_faces.face((1280., 800.), across).unwrap().wallpaper;
                assert_eq!(wallpaper.display, Some(across));
                wallpaper.image.as_ref().unwrap().0.id
            })
        })
    };
    let holds = |desk: &mut Desk, image: &gpui::RenderImage| {
        [1, 7].map(|id| desk.on(id).update(|window, _| window.has_image_atlas_entry(image)))
    };
    let first = picture(1);
    show(&mut desk, &first);
    desk.lock(true);
    assert_eq!(ready(&desk), [first.image.id; 2]);
    assert_eq!(holds(&mut desk, &first.image), [true; 2]);
    desk.click(7, MouseButton::Left);
    let second = picture(2);
    show(&mut desk, &second);
    assert_eq!(ready(&desk), [second.image.id; 2]);
    assert_eq!(holds(&mut desk, &second.image), [true; 2]);
    assert_eq!(holds(&mut desk, &first.image), [false; 2]);
}

#[derive(Clone, Debug)]
enum Step {
    Plug(u64),
    Unplug(u64),
    Click(usize),
    Type(char),
    Backspace,
    Submit,
    Answer(bool),
    LateAnswer,
    Lock(bool),
    Leave,
    Save(Choice),
    PixelsArrive,
    Preview(bool),
}

#[derive(Clone, Copy, Debug)]
enum Choice {
    Desktop(usize),
    Plain,
    Own(usize),
    Follow,
    Look(u8),
}

fn choices() -> impl Strategy<Value = Choice> {
    prop_oneof![
        3 => (0_usize..2).prop_map(Choice::Desktop),
        1 => Just(Choice::Plain),
        3 => (2_usize..4).prop_map(Choice::Own),
        1 => Just(Choice::Follow),
        2 => (0_u8..40).prop_map(Choice::Look),
    ]
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        4 => (1_u64..5).prop_map(Step::Plug),
        4 => (1_u64..5).prop_map(Step::Unplug),
        5 => (0_usize..4).prop_map(Step::Click),
        5 => prop::char::range('a', 'e').prop_map(Step::Type),
        1 => Just(Step::Backspace),
        2 => Just(Step::Submit),
        2 => any::<bool>().prop_map(Step::Answer),
        1 => Just(Step::LateAnswer),
        3 => prop::bool::weighted(0.7).prop_map(Step::Lock),
        1 => Just(Step::Leave),
        6 => choices().prop_map(Step::Save),
        5 => Just(Step::PixelsArrive),
        2 => any::<bool>().prop_map(Step::Preview),
    ];
    prop::collection::vec(step, 1..40)
}

const PREVIEWED: usize = 4;

struct Gallery {
    pictures: Vec<RenderedWallpaper>,
    saved: Update,
    on_the_way: VecDeque<Update>,
    previewing: bool,
}

impl Gallery {
    fn new(desk: &mut Desk) -> Self {
        desk.cx.update(|cx| cx.set_global(Recovery::default()));
        let pictures: Vec<_> = (0..=PREVIEWED).map(|mark| picture(mark as u8 + 1)).collect();
        let mut saved = fallback(true, None);
        saved.image = Some(pictures[0].clone());
        saved.saved.wallpaper = Some(pictures[0].info.clone());
        let mut gallery = Self {
            pictures,
            saved,
            on_the_way: VecDeque::new(),
            previewing: false,
        };
        gallery.save(Choice::Desktop(0), desk);
        while gallery.pixels_arrive(desk) {}
        gallery
    }

    fn save(&mut self, choice: Choice, desk: &mut Desk) {
        self.choose(choice);
        self.learn(desk);
        desk.cx.update(|cx| prepare(&desk.model, cx));
    }

    fn learn(&self, desk: &mut Desk) {
        desk.cx.update(|cx| cx.global::<Recovery>().learn(&self.saved.saved));
    }

    fn choose(&mut self, choice: Choice) {
        let supply = |nth: usize| {
            let picture = self.pictures[nth].clone();
            (Some(picture.info.clone()), Some(picture))
        };
        let Update {
            saved,
            image,
            lock_image,
        } = &mut self.saved;
        saved.revision += 1;
        let active = &mut saved.catalog.active;
        match choice {
            Choice::Desktop(nth) => {
                active.wallpaper.plain = None;
                (saved.wallpaper, *image) = supply(nth);
            }
            Choice::Plain => {
                active.wallpaper.plain = Some(PlainWallpaper {
                    kind: Plain::Gradient,
                    kept: None,
                });
                (saved.wallpaper, *image) = (None, None);
            }
            Choice::Own(nth) => {
                active.lock_screen.wallpaper = Some(LockWallpaper::default());
                (saved.lock_wallpaper, *lock_image) = supply(nth);
            }
            Choice::Follow => {
                active.lock_screen.wallpaper = None;
                (saved.lock_wallpaper, *lock_image) = (None, None);
            }
            Choice::Look(dim) => {
                active.colors.canvas = u32::from(dim) << 8;
                active.wallpaper.adjustments.dim = Dim::new(dim).unwrap();
                active.lock_screen.layout = LockScreenLayout::ALL[usize::from(dim) % 4];
            }
        }
        self.on_the_way.push_back(self.saved.clone());
    }

    fn pixels_arrive(&mut self, desk: &mut Desk) -> bool {
        let Some(update) = self.on_the_way.pop_front() else {
            return false;
        };
        self.previewing = false;
        desk.cx.update(|cx| {
            apply_appearance(&desk.model, update, cx);
            cx.refresh_windows();
        });
        true
    }

    fn preview(&mut self, on: bool, desk: &mut Desk) {
        if !self.on_the_way.is_empty() {
            return;
        }
        let mut shown = self.saved.clone();
        if on {
            shown.saved.trial_sequence = Some(1);
            shown.saved.catalog.active.colors.canvas = 0xff_00ff;
            shown.saved.catalog.active.wallpaper.plain = None;
            shown.saved.wallpaper = Some(self.pictures[PREVIEWED].info.clone());
            shown.image = Some(self.pictures[PREVIEWED].clone());
        }
        desk.cx.update(|cx| {
            cx.global::<Recovery>().learn(&shown.saved);
            apply_appearance(&desk.model, shown, cx);
            cx.refresh_windows();
        });
        assert_eq!(desk.model.read_with(desk.cx, |m, _| m.trial_sequence.is_some()), on);
        self.previewing = on;
    }

    fn picture(&self) -> Option<gpui::ImageId> {
        let Update { image, lock_image, .. } = &self.saved;
        let picture = lock_image.as_ref().or(image.as_ref());
        picture.map(|picture| picture.image.id)
    }

    fn assert_nothing_replaced_shows(&self, desk: &mut Desk, step: &Step) {
        let saved = self.picture();
        for (display, screen) in desk.screens() {
            desk.cx.simulate_window_resize(screen.into(), WHOLE);
            let (held, canvas) = desk
                .cx
                .update_window(screen.into(), |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let pictures = self.pictures.iter().map(|picture| &picture.image);
                    let held: Vec<_> = pictures.filter(|image| window.has_image_atlas_entry(image)).collect();
                    let held: Vec<_> = held.into_iter().map(|image| image.id).collect();
                    let ground = window
                        .painted_quads()
                        .first()
                        .and_then(|quad| quad.background.as_solid());
                    (held, ground)
                })
                .unwrap();
            assert!(
                held.iter().all(|image| Some(*image) == saved),
                "{step:?} shows {held:?} on {display}, not {saved:?}"
            );
            assert_ne!(canvas, Some(gpui::rgb(0xff_00ff).into()), "{step:?} on {display}");
        }
    }

    fn assert_settled(&self, desk: &mut Desk, step: &Step) {
        if self.previewing || !self.on_the_way.is_empty() {
            return;
        }
        let canvas = self.saved.saved.catalog.active.colors.canvas;
        for (display, screen) in desk.screens() {
            let (shows, ground) = desk.view(screen).update(|window, _| {
                let pictures = self.pictures.iter().map(|picture| &picture.image);
                let mut held = pictures.filter(|image| window.has_image_atlas_entry(image));
                (
                    held.next().map(|image| image.id),
                    window.painted_quads()[0].background.as_solid(),
                )
            });
            assert_eq!(shows, self.picture(), "{step:?} on {display}");
            assert_eq!(ground, Some(gpui::rgb(canvas).into()), "{step:?} on {display}");
        }
    }
}

#[gpui::test]
fn a_display_plugged_in_after_a_save_brings_nothing_replaced_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut gallery = Gallery::new(&mut desk);
    desk.lock(true);
    gallery.assert_settled(&mut desk, &Step::Lock(true));
    for (id, choice) in [(7, Choice::Desktop(1)), (9, Choice::Own(2)), (11, Choice::Plain)] {
        gallery.choose(choice);
        gallery.learn(&mut desk);
        desk.plug(id);
        let step = Step::Plug(id);
        gallery.assert_nothing_replaced_shows(&mut desk, &step);
        gallery.pixels_arrive(&mut desk);
        gallery.assert_nothing_replaced_shows(&mut desk, &step);
        desk.cx.run_until_parked();
        gallery.assert_settled(&mut desk, &step);
    }
}

#[derive(Default)]
struct Expected {
    displays: BTreeSet<u64>,
    signs_in: Option<u64>,
    visible: bool,
    password: String,
    busy: bool,
    error: Option<String>,
}

fn walk(steps: Vec<Step>) {
    let mut cx = TestAppContext::single();
    let mut desk = Desk::new(&mut cx);
    let mut gallery = Gallery::new(&mut desk);
    let mut late = None;
    let mut left = None;
    let mut locked = false;
    let mut expected = Expected {
        displays: BTreeSet::from([FIRST]),
        ..Expected::default()
    };
    for step in steps {
        let has_keys = locked && expected.signs_in.is_some();
        match step.clone() {
            Step::Plug(id) => {
                desk.plug(id);
                expected.displays.insert(id);
            }
            Step::Unplug(id) => {
                desk.unplug(id);
                expected.displays.remove(&id);
            }
            Step::Click(nth) => {
                let Some(id) = expected.displays.iter().nth(nth).copied().filter(|_| locked) else {
                    continue;
                };
                desk.click(id, MouseButton::Left);
                expected.signs_in = Some(id);
                expected.visible = true;
            }
            Step::Type(letter) if has_keys => {
                desk.keys(&letter.to_string());
                if expected.visible && !expected.busy {
                    expected.password.push(letter);
                    expected.error = None;
                }
            }
            Step::Backspace if has_keys => {
                desk.keys("backspace");
                if !expected.busy {
                    expected.password.pop();
                    expected.error = None;
                }
            }
            Step::Submit if has_keys => {
                desk.keys("enter");
                if !expected.busy && !expected.password.is_empty() {
                    expected.password.clear();
                    expected.error = None;
                    expected.busy = true;
                }
            }
            Step::Answer(right) if locked && expected.busy => {
                let result = if right { Ok(()) } else { wrong() };
                expected.error = result.clone().err();
                expected.busy = false;
                let asked_by = desk.session();
                desk.answer(asked_by, result);
            }
            Step::LateAnswer => {
                let Some(late) = late else { continue };
                desk.answer(late, wrong());
            }
            Step::Lock(to) => {
                if locked && !to {
                    late = Some(desk.session());
                }
                desk.lock(to);
                if locked != to {
                    expected = Expected {
                        displays: expected.displays,
                        ..Expected::default()
                    };
                }
                locked = to;
            }
            Step::Leave => {
                left.get_or_insert_with(|| desk.leave());
            }
            Step::Save(choice) => gallery.save(choice, &mut desk),
            Step::PixelsArrive => {
                gallery.pixels_arrive(&mut desk);
            }
            Step::Preview(on) => gallery.preview(on, &mut desk),
            Step::Type(_) | Step::Backspace | Step::Submit | Step::Answer(_) => continue,
        }
        if matches!(step, Step::Type(_) | Step::Backspace | Step::Submit) {
            expected.visible = true;
        }
        gallery.assert_nothing_replaced_shows(&mut desk, &step);
        desk.cx.run_until_parked();
        gallery.assert_nothing_replaced_shows(&mut desk, &step);
        gallery.assert_settled(&mut desk, &step);
        if let Some(left) = &left {
            let kept = !expected.displays.is_empty() || expected.busy || !expected.password.is_empty();
            let goes = !(locked && kept);
            assert_eq!(left.get(), usize::from(goes), "{step:?}");
            if goes {
                assert!(desk.screens().is_empty(), "{step:?}");
                break;
            }
        }
        let covered: Vec<_> = desk.screens().iter().map(|(display, _)| *display).collect();
        if !locked {
            assert!(covered.is_empty(), "{step:?} left {covered:?}");
            continue;
        }
        expected.signs_in = expected
            .signs_in
            .filter(|on| expected.displays.contains(on))
            .or_else(|| expected.displays.first().copied());
        let on: Vec<_> = expected.signs_in.into_iter().collect();
        assert_eq!(covered, Vec::from_iter(expected.displays.clone()), "{step:?}");
        assert_eq!(desk.with_keyboard(), on, "{step:?}");
        let controls = if expected.visible { &on[..] } else { &[] };
        assert_eq!(desk.with_controls(), controls, "{step:?}");
        for id in covered {
            let mut view = desk.on(id);
            assert_eq!(view.debug_bounds("Lock time").is_some(), Some(id) == expected.signs_in);
            assert_eq!(view.update(|window, _| window.cursor_hidden()), !expected.visible);
        }
        let shown = desk.cx.update(|cx| sign_in_screen(&desk.model, cx)).is_some();
        assert_eq!(shown, expected.signs_in.is_some(), "{step:?}");
        let state = (expected.password.clone(), expected.busy, expected.error.clone());
        assert_eq!(desk.state(), state, "{step:?}");
    }
    desk.cx.quit();
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]
    #[test]
    fn one_display_signs_in_and_none_shows_a_replaced_picture_whatever_happens(steps in steps()) {
        walk(steps);
    }
}
