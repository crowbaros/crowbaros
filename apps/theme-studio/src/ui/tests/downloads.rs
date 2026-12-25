// SPDX-License-Identifier: MIT

use super::{
    Desk, Key, Studio, click, keys,
    market::{Shop, heavy, theme},
    press, read, says, tree, typed,
    wallpapers::{put, reads},
};
use crate::ui::{
    Action, Page,
    library::RowId,
    session::Session,
    work::{Job, Proceed, Question},
};
use crowbar_actions::appearance::{
    WallpaperChange,
    library::{
        Imported, Watch, WorkingTheme, artwork_fixture, delete_theme, import_omarchy,
        marketplace::fixture::{Published, Site},
        open_theme, save_imported, save_theme,
    },
};
use crowbar_theme::{color::Rgb, extract::Study, wallpaper::Plain};
use gpui::{
    Entity, Role, TestAppContext, VisualTestContext,
    proptest::{
        collection::vec,
        prelude::*,
        test_runner::{RngSeed, TestRunner},
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    panic::AssertUnwindSafe,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug)]
enum Act {
    Import,
    Whole,
    Replace,
    Choose(usize),
    Download,
    Finish,
    FinishWhileSaving,
    FinishWhileBusy,
    Cancel,
    ByHand,
    Remove,
    Edit(u32),
    Undo,
    Redo,
    Save,
    Copy,
    Counterpart,
    Change(u32),
    Delete(bool),
    Note(usize),
    Window,
}

impl Act {
    fn finishes(self) -> bool {
        matches!(self, Self::Finish | Self::FinishWhileSaving | Self::FinishWhileBusy)
    }
}

fn act(draw: u32, open: &Held, running: usize, is_ours: bool, expected: &Expected) -> Act {
    let seed = draw >> 8;
    let nth = seed as usize;
    let bay = expected.offers.get("bay");
    let when = |possible: bool, weight| if possible { weight } else { 0 };
    let acts = [
        (when(bay.is_none(), 40), Act::Import),
        (when(bay.is_none(), 4), Act::Whole),
        (when(bay.is_some(), 1), Act::Replace),
        (4, Act::Choose(nth)),
        (when(open.waits && !open.has && !open.runs, 40), Act::Download),
        (when(running > 0, 3), Act::Finish),
        (when(running > 0, 8), Act::FinishWhileSaving),
        (when(running > 0, 2), Act::FinishWhileBusy),
        (when(open.runs, 1), Act::Cancel),
        (when(is_ours && !open.has, if open.runs { 10 } else { 2 }), Act::ByHand),
        (when(is_ours && open.has, 3), Act::Remove),
        (3, Act::Edit(seed)),
        (3, Act::Undo),
        (1, Act::Redo),
        (if open.waits && open.has { 24 } else { 3 }, Act::Save),
        (if open.runs { 12 } else { 2 }, Act::Copy),
        (1, Act::Counterpart),
        (when(bay.is_some(), if open.runs { 18 } else { 2 }), Act::Change(seed)),
        (when(bay.is_some(), 2), Act::Delete(seed.is_multiple_of(2))),
        (when(running == 0 && bay == Some(&true), 3), Act::Note(nth % 3)),
        (when(running == 0, 1), Act::Window),
    ];
    let total: u32 = acts.iter().map(|(weight, _)| weight).sum();
    let mut left = draw % total;
    let chosen = acts.into_iter().find(|(weight, _)| {
        let is_here = left < *weight;
        left = left.saturating_sub(*weight);
        is_here
    });
    chosen.unwrap().1
}

fn wait(studio: &Entity<Studio>, cx: &mut VisualTestContext, done: impl Fn(&Studio) -> bool) {
    for _ in 0..4000 {
        cx.run_until_parked();
        if read(studio, cx, &done) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("nothing came of it");
}

fn sessions(s: &Studio) -> impl Iterator<Item = &Session> {
    s.session.iter().chain(&s.kept)
}

fn downloads(s: &Studio) -> usize {
    sessions(s).filter(|session| session.download.is_some()).count()
}

fn is_open(s: &Studio) -> bool {
    !s.busy && !s.opening() && s.session.as_ref().is_some_and(|session| !session.loading)
}

fn place(theme: &WorkingTheme, night: [u8; 32]) -> Option<usize> {
    theme
        .pictures()
        .iter()
        .position(|picture| picture.preview().digest == night)
}

struct Seen {
    row: RowId,
    has: bool,
    offers: bool,
    runs: bool,
    version: Option<String>,
    is_current: bool,
}

fn seen(s: &Studio, desk: &Desk, night: [u8; 32]) -> Vec<Seen> {
    let look = |session: &Session| {
        let theme = &session.theme;
        let saved = theme.id().and_then(|id| desk.store.get_theme(id));
        Seen {
            row: RowId::of(session),
            has: place(theme, night).is_some(),
            offers: theme.left().is_some(),
            runs: session.download.is_some(),
            version: theme.version(),
            is_current: saved.is_some_and(|saved| Some(saved.version()) == theme.version()),
        }
    };
    sessions(s).map(look).collect()
}

fn bay() -> RowId {
    RowId::Theme("bay".into())
}

struct Stage {
    shop: Shop,
    night: String,
    digest: [u8; 32],
    light: Imported,
    whole: Imported,
    by_hand: PathBuf,
    is_held: Cell<bool>,
}

impl Stage {
    fn new() -> Self {
        let (bay, shop) = heavy();
        let watch = Watch {
            cancelled: &|| false,
            progress: &|_| (),
        };
        let fetched = |all| import_omarchy(&shop.desk.paths, "bay", all, watch).unwrap();
        let light = fetched(false);
        let theme = Published {
            sizes: Vec::new(),
            ..bay.clone()
        };
        shop.site.publish(&[theme]).unwrap();
        let whole = fetched(true);
        let dawn = Site::raw_url(&bay, "backgrounds/dawn.png");
        shop.site.put(&dawn, &vec![0; 30_000_000]).unwrap();
        let by_hand = shop.desk.dir.path().join("mine.png");
        let picture = bay.pictures.iter().find(|(name, _)| name == "night.png");
        fs::write(&by_hand, &picture.unwrap().1).unwrap();
        let mut pictures = whole.theme.pictures().iter();
        let night = pictures.find(|picture| picture.name() == "night.png");
        Self {
            night: Site::raw_url(&bay, "backgrounds/night.png"),
            digest: night.unwrap().preview().digest,
            shop,
            light,
            whole,
            by_hand,
            is_held: Cell::new(false),
        }
    }

    fn desk(&self) -> Desk {
        let mut desk = Desk::new();
        desk.paths = desk
            .paths
            .with_curl(self.shop.site.curl())
            .with_cache_dir(desk.dir.path().join("cache"));
        desk.save("Cove", &[]);
        desk
    }

    fn hold(&self, wanted: bool) {
        if self.is_held.replace(wanted) != wanted {
            let site = &self.shop.site;
            if wanted {
                site.hold(&self.night)
            } else {
                site.release(&self.night)
            }
            .unwrap();
        }
    }
}

fn note(desk: &Desk, id: &str) -> PathBuf {
    let notes = "cache/omarchy-marketplace/wallpapers-left";
    desk.dir.path().join(notes).join(format!("{id}.json"))
}

#[derive(Default)]
struct Expected {
    offers: BTreeMap<String, bool>,
    spoiled: BTreeSet<String>,
    held: HashMap<RowId, Held>,
}

#[derive(Clone, Default)]
struct Held {
    waits: bool,
    has: bool,
    runs: bool,
    version: Option<String>,
}

impl Expected {
    fn wrote(&mut self, id: &str, offers: bool) {
        self.offers.insert(id.to_owned(), offers);
        self.spoiled.remove(id);
    }

    fn lost(&mut self, id: &str) {
        self.offers.remove(id);
        self.spoiled.remove(id);
    }
}

const STATES: [&str; 7] = [
    "two downloads at once",
    "a download that ended around a save",
    "a wallpaper added by hand while it is downloaded",
    "a save that wrote the wallpaper",
    "a finished download",
    "a download that went on when its theme changed elsewhere",
    "a window after a note named a file twice",
];

type Tally = Rc<RefCell<BTreeMap<&'static str, usize>>>;

fn perform(stage: &Stage, draws: Vec<u32>, tally: &Tally, cx: &mut TestAppContext) {
    let count = |what| *tally.borrow_mut().entry(what).or_default() += 1;
    cx.executor().allow_parking();
    let desk = &stage.desk();
    let (paths, digest) = (&desk.paths, stage.digest);
    let version = |id: &str| desk.store.get_theme(id).map(|theme| theme.version());
    let mut expected = Expected::default();
    let mut draws = draws.into_iter().peekable();
    while draws.peek().is_some() {
        let (studio, cx) = desk.launch(cx, Some(crate::Open::Theme("cove".into())));
        wait(&studio, cx, is_open);
        let now = read(&studio, cx, |s| seen(s, desk, digest));
        let cove = Held {
            has: now[0].has,
            version: now[0].version.clone(),
            ..Held::default()
        };
        expected.held = HashMap::from([(now[0].row.clone(), cove)]);
        while let Some(draw) = draws.next() {
            let row = read(&studio, cx, |s| s.session.as_ref().map(RowId::of).unwrap());
            let open = expected.held[&row].clone();
            let running = expected.held.values().filter(|held| held.runs).count();
            let versions: BTreeMap<_, _> = desk
                .store
                .library()
                .into_iter()
                .map(|entry| (entry.theme.id.clone(), entry.theme.version()))
                .collect();
            let is_ours = match &row {
                RowId::Theme(id) => id == "cove" || expected.offers.contains_key(id),
                RowId::New(_) => true,
            };
            let act = act(draw, &open, running, is_ours, &expected);
            println!("{act:?}");
            let mut resets = false;
            match act {
                Act::Import => {
                    let saved = save_imported(paths, &stage.light, &|| false).unwrap();
                    let session = Session::from_market(stage.light.clone(), saved).unwrap();
                    keys(cx, "ctrl-r");
                    wait(&studio, cx, is_open);
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.enter(session, w, cx)));
                    expected.wrote("bay", true);
                    resets = true;
                }
                Act::Whole => {
                    save_imported(paths, &stage.whole, &|| false).unwrap();
                    keys(cx, "ctrl-r");
                    expected.wrote("bay", false);
                    resets = true;
                }
                Act::Replace => {
                    let theme = open_theme(paths, "bay").unwrap();
                    delete_theme(paths, "bay", &theme.version().unwrap()).unwrap();
                    desk.save("Bay", &[]);
                    let other = save_imported(paths, &stage.whole, &|| false).unwrap();
                    keys(cx, "ctrl-r");
                    expected.wrote("bay", false);
                    expected.wrote(other.id().unwrap(), false);
                    resets = true;
                }
                Act::Choose(nth) => {
                    let mut rows = vec![RowId::Theme("cove".into())];
                    rows.extend(expected.offers.keys().cloned().map(RowId::Theme));
                    let kept = read(&studio, cx, |s| s.kept.iter().map(RowId::of).collect::<Vec<_>>());
                    rows.extend(kept.into_iter().filter(|row| matches!(row, RowId::New(_))));
                    press(&studio, cx, Key::Row(rows[nth % rows.len()].clone()));
                }
                Act::Download => {
                    stage.hold(true);
                    let asked = || {
                        stage
                            .shop
                            .site
                            .requests()
                            .iter()
                            .filter(|url| **url == stage.night)
                            .count()
                    };
                    let before = asked();
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::FetchLeft, w, cx)));
                    wait(&studio, cx, |_| asked() > before);
                    expected.held.get_mut(&row).unwrap().runs = true;
                    if running > 0 {
                        count(STATES[0]);
                    }
                }
                Act::Finish => (),
                Act::FinishWhileSaving => cx.update(|w, cx| {
                    studio.update(cx, |s, cx| {
                        s.execute(Action::Save, w, cx);
                        if s.busy {
                            count(STATES[1]);
                            stage.hold(false);
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    });
                }),
                Act::FinishWhileBusy => {
                    let shown = |s: &Studio| sessions(s).map(|s| place(&s.theme, digest)).collect::<Vec<_>>();
                    let before = read(&studio, cx, shown);
                    cx.update(|_, cx| studio.update(cx, |s, _| s.busy = true));
                    stage.hold(false);
                    let arrived = |session: &Session| session.download.as_ref().is_none_or(|it| it.read.is_some());
                    wait(&studio, cx, |s| sessions(s).all(arrived));
                    assert_eq!(read(&studio, cx, shown), before, "something joined a busy window");
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.rest(w, cx)));
                }
                Act::Cancel => {
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::StopLeft, w, cx)));
                    expected.held.get_mut(&row).unwrap().runs = false;
                }
                Act::ByHand => {
                    let job = Job::AddPictures(vec![stage.by_hand.clone()]);
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.run(job, w, cx)));
                    expected.held.get_mut(&row).unwrap().has = true;
                    if open.runs {
                        count(STATES[2]);
                    }
                }
                Act::Remove => {
                    let index = read(&studio, cx, |s| place(s.theme().unwrap(), digest).unwrap());
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::ShowPicture(index), w, cx)));
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::RemovePicture, w, cx)));
                    expected.held.get_mut(&row).unwrap().has = false;
                }
                Act::Edit(seed) => {
                    let study = Study::ALL[seed as usize % Study::ALL.len()];
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::Mood(study), w, cx)));
                }
                Act::Undo => keys(cx, "ctrl-z"),
                Act::Redo => keys(cx, "ctrl-shift-z"),
                Act::Save => keys(cx, "ctrl-s"),
                Act::Copy => cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::Duplicate, w, cx))),
                Act::Counterpart => {
                    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::Counterpart, w, cx)));
                }
                Act::Change(seed) => {
                    let mut theme = open_theme(paths, "bay").unwrap();
                    theme.choose_accent(Rgb::from_color(seed));
                    save_theme(paths, &theme).unwrap();
                    keys(cx, "ctrl-r");
                    if version("bay") != versions.get("bay").cloned() {
                        expected.spoiled.remove("bay");
                    }
                }
                Act::Delete(here) => {
                    let version = versions["bay"].clone();
                    if here {
                        let entries = desk.store.library();
                        let entry = entries.iter().find(|entry| entry.theme.id == "bay").unwrap();
                        let question = Question::delete(entry, version, false, None);
                        let Proceed::Run(job @ Job::Delete(_)) = question.proceed else {
                            panic!()
                        };
                        cx.update(|w, cx| studio.update(cx, |s, cx| s.run(job, w, cx)));
                    } else {
                        delete_theme(paths, "bay", &version).unwrap();
                        keys(cx, "ctrl-r");
                    }
                    expected.lost("bay");
                    resets = true;
                }
                Act::Note(kind) => {
                    let file = note(desk, "bay");
                    let text = fs::read_to_string(&file).unwrap();
                    let (start, files) = text.split_once("\"files\":[").unwrap();
                    let (first, _) = files.split_once('}').unwrap();
                    match kind {
                        0 => fs::remove_file(file).unwrap(),
                        1 => fs::write(file, start).unwrap(),
                        _ => fs::write(file, format!("{start}\"files\":[{first}}},{first}}}]}}")).unwrap(),
                    }
                    expected.wrote("bay", false);
                    if kind == 2 && draws.peek().is_some() {
                        count(STATES[6]);
                    }
                    if kind > 0 {
                        expected.spoiled.insert("bay".into());
                    }
                    break;
                }
                Act::Window => break,
            }
            if act.finishes() {
                stage.hold(false);
                wait(&studio, cx, |s| downloads(s) == 0);
            }
            wait(&studio, cx, is_open);

            let now = read(&studio, cx, |s| seen(s, desk, digest));
            let saves = matches!(act, Act::Save | Act::FinishWhileSaving);
            if let (true, RowId::Theme(id)) = (saves, &now[0].row)
                && version(id) != versions.get(id).cloned()
            {
                expected.wrote(id, open.waits && !open.has);
                if open.waits && open.has {
                    count(STATES[3]);
                }
            }
            if saves || matches!(act, Act::Copy | Act::Counterpart) {
                let runs = open.runs && !now.iter().any(|seen| seen.row == row && seen.row != now[0].row);
                let held = Held { runs, ..open.clone() };
                expected.held.insert(now[0].row.clone(), held);
            }
            if act.finishes() {
                for held in expected.held.values_mut().filter(|held| held.runs) {
                    held.has = true;
                    held.runs = false;
                    count(STATES[4]);
                }
            }
            let mut held = HashMap::new();
            for seen in &now {
                let known = expected.held.get(&seen.row).filter(|_| !resets);
                let offers = match &seen.row {
                    RowId::Theme(id) => expected.offers.get(id) == Some(&true),
                    RowId::New(_) => false,
                };
                let before = expected.held.get(&seen.row).or_else(|| expected.held.get(&bay()));
                let waits = if seen.is_current {
                    offers
                } else {
                    before.is_some_and(|held| held.waits)
                };
                if let Some(known) = known {
                    let reloaded = !saves && seen.is_current && seen.version != known.version;
                    if reloaded && known.runs && offers {
                        count(STATES[5]);
                    }
                    assert_eq!(
                        seen.runs,
                        known.runs && (!reloaded || offers),
                        "{:?} after {act:?}",
                        seen.row
                    );
                    if !matches!(act, Act::Undo | Act::Redo) || seen.row != row {
                        assert_eq!(seen.has, known.has, "a wallpaper of {:?} after {act:?}", seen.row);
                    }
                }
                assert_eq!(
                    seen.offers,
                    waits && !seen.has,
                    "{:?} in the window after {act:?}",
                    seen.row
                );
                let entry = Held {
                    waits,
                    has: seen.has,
                    runs: seen.runs,
                    version: seen.version.clone(),
                };
                held.insert(seen.row.clone(), entry);
            }
            expected.held = held;

            for (id, &offers) in &expected.offers {
                let saved = open_theme(paths, id).unwrap();
                assert_eq!(saved.left().is_some(), offers, "{id} in the library after {act:?}");
                let kept = note(desk, id).exists();
                assert_eq!(
                    kept,
                    offers || expected.spoiled.contains(id),
                    "the note of {id} after {act:?}"
                );
            }
            if !versions.contains_key("bay") && !expected.offers.contains_key("bay") {
                assert!(!note(desk, "bay").exists());
            }
            let tree = tree(cx);
            let buttons = tree.controls.iter().filter(|item| item.role == Role::Button);
            let found = buttons.filter(|item| ["Download", "Cancel"].contains(&item.name.as_str()));
            assert_eq!(
                found.count(),
                usize::from(now[0].runs || now[0].offers),
                "after {act:?}"
            );
        }
    }
}

#[test]
fn the_offer_of_wallpapers_ends_only_with_a_save_that_wrote_them_and_none_is_lost() {
    let config = ProptestConfig {
        cases: 10,
        max_shrink_time: 20_000,
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(0),
        ..Default::default()
    };
    let tally = Tally::default();
    let stage = Rc::new(Stage::new());
    let run = |(seed, draws): (u64, Vec<u32>)| {
        let shared = AssertUnwindSafe((stage.clone(), tally.clone()));
        gpui::run_test_once(
            seed,
            Box::new(move |dispatcher| {
                let AssertUnwindSafe((stage, tally)) = { shared };
                let mut cx = TestAppContext::build(dispatcher.clone(), None);
                perform(&stage, draws, &tally, &mut cx);
                dispatcher.run_until_parked();
                cx.executor().forbid_parking();
                cx.quit();
                dispatcher.run_until_parked();
            }),
        );
        Ok(())
    };
    let steps = (any::<u64>().no_shrink(), vec(any::<u32>(), 20..60));
    TestRunner::new(config).run(&steps, run).unwrap();
    for state in STATES {
        assert!(tally.borrow().contains_key(state), "never reached {state}");
    }
}

async fn import(studio: &Entity<Studio>, cx: &mut VisualTestContext) {
    keys(cx, "ctrl-p");
    click(cx, Role::Tab, "Marketplace");
    cx.condition(
        studio,
        |s, _| matches!(&s.page, Some(Page::Import(page)) if page.settled()),
    )
    .await;
    click(cx, Role::Button, "Import Bay");
    cx.condition(studio, |s, _| s.page.is_none()).await;
    cx.run_until_parked();
}

#[gpui::test]
async fn a_theme_and_its_copy_download_at_once_and_each_gets_its_own_wallpaper(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    import(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked(&night, 1, cx);
    for (step, copies) in [("ctrl-d", 1), ("ctrl-d", 2)] {
        keys(cx, step);
        click(cx, Role::Button, "Download");
        shop.until_asked(&night, copies + 1, cx);
    }
    click(cx, Role::Button, "Cancel");
    says(cx, "Download stopped.");
    assert_eq!(read(&studio, cx, downloads), 2);
    shop.site.release(&night).unwrap();
    wait(&studio, cx, |s| downloads(s) == 0);
    let mut found = read(&studio, cx, |s| {
        let held = sessions(s).map(|session| (session.title(), session.theme.pictures().len()));
        held.collect::<Vec<_>>()
    });
    found.sort();
    let expected = [("Bay", 1), ("Bay copy", 1), ("Bay copy copy", 0)];
    assert_eq!(found, expected.map(|(name, count)| (name.to_owned(), count)));
}

#[gpui::test]
async fn a_wallpaper_added_by_hand_is_offered_no_more_and_is_not_called_unreadable(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    import(&studio, cx).await;
    let mine = shop.desk.dir.path().join("mine.png");
    fs::write(
        &mine,
        &bay.pictures.iter().find(|(name, _)| name == "night.png").unwrap().1,
    )
    .unwrap();
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    let add = Job::AddPictures(vec![mine]);
    cx.update(|w, cx| studio.update(cx, |s, cx| s.run(add, w, cx)));
    wait(&studio, cx, |s| !s.busy);
    shop.site.release(&night).unwrap();
    wait(&studio, cx, |s| downloads(s) == 0);
    says(cx, "The theme has 1 of these wallpapers already. 1 could not be read.");
    read(&studio, cx, |s| {
        assert!(!s.error && s.theme().unwrap().left().is_none());
    });
    keys(cx, "ctrl-s");
    wait(&studio, cx, |s| !s.busy && !s.dirty());
    let asked = shop.site.requests().len();
    let (studio, cx) = shop.desk.launch(cx, Some(crate::Open::Theme("bay".into())));
    wait(&studio, cx, is_open);
    assert!(!tree(cx).controls.iter().any(|item| item.name == "Download"));
    assert_eq!(shop.site.requests().len(), asked);
}

#[gpui::test]
async fn wallpapers_that_arrive_leave_a_gradient_until_the_person_chooses_one(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let note = "The desktop keeps its gradient.";
    for is_plain in [true, false] {
        let (_, shop) = heavy();
        let desk = &shop.desk;
        let gradient = is_plain.then(|| put(desk, WallpaperChange::Plain(Plain::Gradient)));
        let (studio, cx) = desk.open(cx);
        import(&studio, cx).await;
        let selected = |cx: &mut VisualTestContext| read(&studio, cx, |s| s.theme().unwrap().selected());
        let apply = |cx: &mut VisualTestContext| {
            keys(cx, "ctrl-shift-a");
            wait(&studio, cx, |s| !s.busy && !s.dirty());
            tree(cx).assert_visible(Role::Button, "Applied");
            desk.store.display_appearance().unwrap()
        };
        assert_eq!(selected(cx), None);
        assert!(
            !reads(cx, "The desktop keeps"),
            "the offer says enough while the theme has no wallpaper"
        );
        click(cx, Role::Button, "Download");
        wait(&studio, cx, |s| downloads(s) == 0);
        says(cx, "1 wallpaper added.");
        assert_eq!(selected(cx), (!is_plain).then_some(0));
        let next = if is_plain { Key::Add } else { Key::Picture(0) };
        assert!(cx.update(|w, cx| studio.read(cx).focused(&next, w)));
        assert_eq!(reads(cx, note), is_plain);
        read(&studio, cx, |s| assert!(!s.theme().unwrap().chose_wallpaper()));
        let Some(gradient) = gradient else {
            assert_eq!(apply(cx).background(), Some("night.png"));
            continue;
        };
        let mine = Job::AddPictures(vec![desk.picture("mine.png", [90, 60, 140])]);
        cx.update(|w, cx| studio.update(cx, |s, cx| s.run(mine, w, cx)));
        wait(&studio, cx, |s| !s.busy);
        assert_eq!(selected(cx), Some(1));
        click(cx, Role::Button, "Remove");
        assert_eq!(selected(cx), None, "nobody chose the one that is left");
        let after = apply(cx);
        assert_eq!((after.theme_id(), after.wallpaper()), ("bay", gradient.wallpaper()));
        assert_eq!(selected(cx), None);
        press(&studio, cx, Key::Picture(0));
        let after = apply(cx);
        assert_eq!((after.background(), after.wallpaper().plain), (Some("night.png"), None));
    }
}

#[gpui::test]
async fn a_theme_from_the_marketplace_opens_without_a_choice_while_the_desktop_has_a_gradient(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3)]);
    let gradient = put(&shop.desk, WallpaperChange::Plain(Plain::Gradient));
    let (studio, cx) = shop.desk.open(cx);
    import(&studio, cx).await;
    read(&studio, cx, |s| {
        let theme = s.theme().unwrap();
        assert!(!theme.pictures().is_empty());
        assert_eq!(theme.selected(), None);
    });
    assert!(reads(cx, "The desktop keeps its gradient."));
    keys(cx, "ctrl-shift-a");
    wait(&studio, cx, |s| !s.busy);
    let after = shop.desk.store.display_appearance().unwrap();
    assert_eq!((after.theme_id(), after.wallpaper()), ("bay", gradient.wallpaper()));
}

#[gpui::test]
async fn wallpapers_that_arrive_while_the_agent_makes_one_stay_beside_it(cx: &mut TestAppContext) {
    const WAIT: Duration = Duration::from_secs(30);
    cx.executor().allow_parking();
    let (bay, mut shop) = heavy();
    let socket = shop.desk.dir.path().join("lever");
    let listener = artwork_fixture::bind(&mut shop.desk.paths, socket).unwrap();
    let made = fs::read(shop.desk.picture("Sea foam.png", [25, 146, 184])).unwrap();
    let (studio, cx) = shop.desk.open(cx);
    import(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked(&night, 1, cx);
    let status = artwork_fixture::provider();
    std::thread::scope(|scope| {
        scope.spawn(|| drop(artwork_fixture::status(&listener, &status).unwrap()));
        click(cx, Role::Button, "Add a wallpaper");
        click(cx, Role::MenuItem, "Generate with Agent…");
    });
    typed(cx, "Sea foam");
    std::thread::scope(|scope| {
        let (asked, was_asked) = std::sync::mpsc::channel();
        let (go, may_answer) = std::sync::mpsc::channel();
        let (listener, status, made) = (&listener, &status, &made);
        scope.spawn(move || {
            let mut peer = artwork_fixture::status(listener, status).unwrap();
            let until = Instant::now() + WAIT;
            let request = peer.read_frame_before::<serde_json::Value>(until).unwrap();
            asked.send(()).unwrap();
            may_answer.recv_timeout(WAIT).unwrap();
            let image = artwork_fixture::generated(&request, made, 32, 18).unwrap();
            peer.write_frame_before(&image, until).unwrap();
        });
        keys(cx, "enter");
        was_asked.recv_timeout(WAIT).unwrap();
        shop.site.release(&night).unwrap();
        wait(&studio, cx, |s| downloads(s) == 0);
        go.send(()).unwrap();
        wait(&studio, cx, |s| s.page.is_none() && !s.busy);
    });
    says(cx, "Wallpaper added.");
    let held = |s: &Studio| {
        let theme = s.theme().unwrap();
        (
            theme.pictures().len(),
            theme.pictures()[0].name().to_owned(),
            theme.left().is_none(),
        )
    };
    assert_eq!(read(&studio, cx, held), (2, "night.png".to_owned(), true));
    keys(cx, "ctrl-z");
    assert_eq!(read(&studio, cx, held), (1, "night.png".to_owned(), true));
}
