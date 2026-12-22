use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::date_time::ClockBackend;
use crowbar_actions::time_format::TimeFormat;
use crowbar_actions::time_zone::{ClockStatus, CurrentZone, Zone};
use crowbar_protocol::settings::{ControlRequest, TIME_ZONE_PICKER};
use crowbar_ui::{assert_window_tree, bind_text_input_keys};
use gpui::{Role, TestAppContext, VisualTestContext};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

const NOON: i64 = 1_797_940_800;

pub(super) struct Clock {
    zone: Mutex<Option<String>>,
    refuse: bool,
    overtaken_by: Option<&'static str>,
    sync: Mutex<Result<ClockStatus, String>>,
    asked: Mutex<Vec<String>>,
    later: AtomicI64,
    no_zones: AtomicBool,
    saved_format: Mutex<Option<TimeFormat>>,
    suggestions: Mutex<Result<bool, String>>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            zone: Mutex::new(Some("UTC".into())),
            refuse: false,
            overtaken_by: None,
            sync: Mutex::new(Ok(ClockStatus {
                synced: true,
                last_sync: Some(NOON - 180),
            })),
            asked: Mutex::default(),
            later: AtomicI64::new(0),
            no_zones: AtomicBool::new(false),
            saved_format: Mutex::default(),
            suggestions: Mutex::new(Ok(true)),
        }
    }
}

fn places() -> Vec<Zone> {
    let mut zones: Vec<Zone> = [
        ("Africa/Abidjan", "Abidjan", "Côte d'Ivoire", 0),
        ("Asia/Kolkata", "Kolkata", "India", 330),
        ("Europe/Paris", "Paris", "France", 60),
        ("Europe/Stockholm", "Stockholm", "Sweden", 60),
        ("UTC", "UTC", "", 0),
    ]
    .map(|(zone, city, country, utc_offset_minutes)| Zone {
        zone: zone.into(),
        city: city.into(),
        country: country.into(),
        region: String::new(),
        utc_offset_minutes,
    })
    .into();
    zones.extend((0..40).map(|n| Zone {
        zone: format!("Zed/Town_{n}"),
        city: format!("Zed Town {n:02}"),
        country: "Nowhere".into(),
        region: String::new(),
        utc_offset_minutes: 0,
    }));
    zones
}

impl ClockBackend for Clock {
    fn now(&self) -> i64 {
        NOON + self.later.load(Ordering::SeqCst)
    }

    fn current(&self) -> CurrentZone {
        let zone = self.zone.lock().unwrap().clone();
        CurrentZone {
            utc_offset_minutes: places()
                .into_iter()
                .find(|place| Some(&place.zone) == zone.as_ref())
                .map(|place| place.utc_offset_minutes),
            zone,
        }
    }

    fn zones(&self) -> Result<Vec<Zone>, String> {
        if self.no_zones.load(Ordering::SeqCst) {
            return Err("no table".into());
        }
        let mut zones = places();
        if self.later.load(Ordering::SeqCst) > 0 {
            zones
                .iter_mut()
                .filter(|zone| zone.country == "Sweden")
                .for_each(|zone| zone.utc_offset_minutes += 60);
        }
        Ok(zones)
    }

    fn sync(&self) -> Result<ClockStatus, String> {
        self.sync.lock().unwrap().clone()
    }

    fn set_time_format(&self, format: TimeFormat) -> Result<(), String> {
        if self.refuse {
            return Err("The disk is full.".into());
        }
        *self.saved_format.lock().unwrap() = Some(format);
        Ok(())
    }

    fn suggestions(&self) -> Result<bool, String> {
        self.suggestions.lock().unwrap().clone()
    }

    fn set_suggestions(&self, enabled: bool) -> Result<(), String> {
        if self.refuse {
            return Err("The disk is full.".into());
        }
        *self.suggestions.lock().unwrap() = Ok(enabled);
        Ok(())
    }

    fn set_zone(&self, zone: &str) -> Result<(), String> {
        self.asked.lock().unwrap().push(zone.into());
        if self.refuse {
            return Err("The root helper did not answer.".into());
        }
        *self.zone.lock().unwrap() = Some(self.overtaken_by.unwrap_or(zone).into());
        Ok(())
    }
}

fn open<'a>(
    clock: &Arc<Clock>,
    dir: &tempfile::TempDir,
    cx: &'a mut TestAppContext,
) -> (gpui::Entity<Settings>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    backends.clock = clock.clone();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    (view, cx)
}

fn options(cx: &mut VisualTestContext) -> Vec<String> {
    assert_window_tree(cx)
        .controls
        .iter()
        .filter(|control| control.role == Role::ListBoxOption)
        .map(|control| control.name.clone())
        .collect()
}

const UTC: &str = "Time zone: UTC · 12:00 PM";
const STOCKHOLM: &str = "Time zone: Stockholm · 1:00 PM";
const SEARCH: &str = "Search time zones";

#[gpui::test]
fn a_search_and_enter_change_the_zone_and_the_focus_returns(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    visible(cx, Role::Group, "Clock sync: Synced");
    click_control(cx, Role::Button, UTC);
    focused(cx, Role::TextInput, SEARCH);
    assert!(options(cx).contains(&"UTC".to_owned()));
    cx.simulate_input("sweden");
    cx.run_until_parked();
    assert_eq!(options(cx), ["Stockholm, Sweden"]);
    keypress(cx, "enter");
    focused(cx, Role::Button, STOCKHOLM);
    assert!(options(cx).is_empty());
    assert_eq!(*clock.asked.lock().unwrap(), ["Europe/Stockholm"]);
}

#[gpui::test]
fn arrows_move_through_the_whole_list_and_escape_changes_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    for _ in 0..60 {
        keypress(cx, "down");
    }
    visible(cx, Role::ListBoxOption, "Zed Town 39, Nowhere");
    keypress(cx, "escape");
    focused(cx, Role::Button, UTC);
    click_control(cx, Role::Button, UTC);
    keypress(cx, "up");
    keypress(cx, "enter");
    focused(cx, Role::Button, STOCKHOLM);
    assert_eq!(*clock.asked.lock().unwrap(), ["Europe/Stockholm"]);
}

#[gpui::test]
fn a_click_chooses_a_zone_and_choosing_the_same_one_asks_for_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    click_control(cx, Role::ListBoxOption, "UTC");
    focused(cx, Role::Button, UTC);
    assert!(clock.asked.lock().unwrap().is_empty());
    click_control(cx, Role::Button, UTC);
    click_control(cx, Role::ListBoxOption, "Stockholm, Sweden");
    focused(cx, Role::Button, STOCKHOLM);
}

#[gpui::test]
fn a_change_that_fails_keeps_the_zone_and_says_why(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock {
        refuse: true,
        ..Default::default()
    });
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("paris");
    keypress(cx, "enter");
    visible(cx, Role::Button, UTC);
    let error = cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).error());
    assert_eq!(error.as_deref(), Some("The root helper did not answer."));
}

#[gpui::test]
fn a_search_with_no_match_says_so_and_enter_does_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("atlantis");
    keypress(cx, "enter");
    visible(cx, Role::Status, "No time zone matches");
    assert!(clock.asked.lock().unwrap().is_empty());
}

#[gpui::test]
fn the_launchers_link_opens_the_picker_from_any_page_and_again_on_its_own(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&Arc::new(Clock::default()), &dir, cx);
    for _ in 0..2 {
        view.update_in(cx, |this, window, cx| {
            this.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some(TIME_ZONE_PICKER.uri.into()),
                    trial_invitation: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        focused(cx, Role::TextInput, SEARCH);
        assert!(!options(cx).is_empty());
        keypress(cx, "escape");
    }
}

#[gpui::test]
fn the_sync_line_tells_a_clock_that_waits_from_one_that_lost_its_servers(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    for (sync, words) in [
        (
            Ok(ClockStatus {
                synced: false,
                last_sync: None,
            }),
            "Clock sync: Not synced yet",
        ),
        (
            Ok(ClockStatus {
                synced: false,
                last_sync: Some(NOON - 7200),
            }),
            "Clock sync: Not synced",
        ),
        (Err("no chrony".to_owned()), "Clock sync: Unavailable"),
    ] {
        *clock.sync.lock().unwrap() = sync;
        keypress(cx, "f5");
        visible(cx, Role::Group, words);
    }
}

#[gpui::test]
fn the_smallest_window_still_finds_and_sets_a_zone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, UTC);
    keypress(cx, "enter");
    focused(cx, Role::TextInput, SEARCH);
    cx.simulate_input("sweden");
    cx.run_until_parked();
    visible(cx, Role::ListBoxOption, "Stockholm, Sweden");
    keypress(cx, "enter");
    focused(cx, Role::Button, STOCKHOLM);
}

fn later(clock: &Clock, cx: &mut VisualTestContext) {
    clock.later.store(3600, Ordering::SeqCst);
    cx.executor().advance_clock(std::time::Duration::from_secs(16));
    cx.run_until_parked();
}

fn active_option(cx: &mut VisualTestContext) -> Option<String> {
    let tree = crowbar_ui::capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let active = report.controls.iter().find(|control| control.id == tree.focus)?;
    (active.role == Role::ListBoxOption).then(|| active.name.clone())
}

#[gpui::test]
fn arrows_tell_a_screen_reader_each_option_and_typing_goes_back_to_the_search(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    keypress(cx, "up");
    assert_eq!(active_option(cx).as_deref(), Some("Stockholm, Sweden"));
    keypress(cx, "home");
    assert_eq!(active_option(cx).as_deref(), Some("Abidjan, Côte d'Ivoire"));
    cx.simulate_input("ind");
    cx.run_until_parked();
    focused(cx, Role::TextInput, SEARCH);
    assert_eq!(options(cx), ["Kolkata, India"]);
    keypress(cx, "down");
    keypress(cx, "backspace");
    focused(cx, Role::TextInput, SEARCH);
    keypress(cx, "down");
    keypress(cx, "escape");
    focused(cx, Role::Button, UTC);
    assert!(clock.asked.lock().unwrap().is_empty());
}

#[gpui::test]
fn the_zone_chosen_now_is_in_view_when_the_list_opens_in_any_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    for (width, height) in [(980., 720.), (800., 460.), (213., 133.)] {
        resize(cx, width, height);
        for _ in 0..2 {
            click_control(cx, Role::Button, UTC);
            visible(cx, Role::ListBoxOption, "UTC");
            keypress(cx, "down");
            keypress(cx, "end");
            keypress(cx, "escape");
        }
    }
}

#[gpui::test]
fn a_choice_made_while_the_page_reads_is_kept_open_and_never_lost(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("sweden");
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        assert!(this.pages.active_mut(crate::PageId::DateTime).refresh(cx));
        this.pages.date_time.choose("Europe/Stockholm", window, cx);
    });
    cx.run_until_parked();
    assert!(clock.asked.lock().unwrap().is_empty());
    assert_eq!(options(cx), ["Stockholm, Sweden"]);
    keypress(cx, "enter");
    focused(cx, Role::Button, STOCKHOLM);
}

#[gpui::test]
fn a_read_that_a_change_overtook_never_brings_the_old_zone_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    let (begun, old) = view.update_in(cx, |this, _, _| this.pages.date_time.read_now());
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("sweden");
    keypress(cx, "enter");
    focused(cx, Role::Button, STOCKHOLM);
    view.update_in(cx, |this, _, cx| {
        this.pages.date_time.observe(begun, old, None);
        cx.notify();
    });
    cx.run_until_parked();
    visible(cx, Role::Button, STOCKHOLM);
}

#[gpui::test]
fn an_open_page_follows_a_zone_changed_elsewhere_and_summer_time_in_the_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    *clock.zone.lock().unwrap() = Some("Asia/Kolkata".into());
    later(&clock, cx);
    let here = "Time zone: Kolkata · 6:30 PM";
    visible(cx, Role::Button, here);
    click_control(cx, Role::Button, here);
    cx.simulate_input("sweden");
    cx.run_until_parked();
    let id = assert_window_tree(cx)
        .find(Role::ListBoxOption, "Stockholm, Sweden")
        .unwrap()
        .id;
    let tree = crowbar_ui::capture_window_tree(cx).unwrap();
    let (_, option) = tree.nodes.iter().find(|(node, _)| *node == id).unwrap();
    assert_eq!(option.description(), Some("3:00 PM now"));
}

#[gpui::test]
fn every_page_can_be_reached_in_a_short_window_with_large_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    super::icons::large_text(&paths, 20, None);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 800., 460.);
    click_control(cx, Role::Tab, "Appearance");
    for page in crate::PageId::ALL.iter().skip(1) {
        keypress(cx, "tab");
        visible(cx, Role::Tab, page.label());
    }
}

#[gpui::test]
fn the_list_closes_when_the_zones_can_no_longer_be_read(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    clock.no_zones.store(true, Ordering::SeqCst);
    later(&clock, cx);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::ListBox, "Time zones").is_none());
    assert!(tree.find(Role::TextInput, SEARCH).is_none());
    keypress(cx, "enter");
    assert!(clock.asked.lock().unwrap().is_empty());
}

#[gpui::test]
fn a_read_that_a_refresh_overtook_never_brings_the_old_zone_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    let (begun, old) = view.update_in(cx, |this, _, _| this.pages.date_time.read_now());
    *clock.zone.lock().unwrap() = Some("Europe/Stockholm".into());
    keypress(cx, "f5");
    visible(cx, Role::Button, STOCKHOLM);
    view.update_in(cx, |this, _, cx| {
        this.pages.date_time.observe(begun, old, None);
        cx.notify();
    });
    cx.run_until_parked();
    visible(cx, Role::Button, STOCKHOLM);
}

#[gpui::test]
fn opening_the_picker_again_over_a_search_highlights_the_zone_the_machine_is_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("india");
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| this.pages.date_time.pick_time_zone(window, cx));
    cx.run_until_parked();
    visible(cx, Role::ListBoxOption, "UTC");
    keypress(cx, "enter");
    focused(cx, Role::Button, UTC);
    assert!(clock.asked.lock().unwrap().is_empty());
}

#[gpui::test]
fn a_zone_changed_elsewhere_retires_what_the_footer_said_of_the_last_change(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("sweden");
    keypress(cx, "enter");
    let footer =
        |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).footer_status());
    assert_eq!(footer(cx), "The time zone is Stockholm.");
    later(&clock, cx);
    assert_eq!(footer(cx), "The time zone is Stockholm.");
    *clock.zone.lock().unwrap() = Some("Asia/Kolkata".into());
    later(&clock, cx);
    assert!(!footer(cx).contains("Stockholm"));
}

#[gpui::test]
fn the_wheel_over_the_list_scrolls_the_list_and_not_the_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&Arc::new(Clock::default()), &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    resize(cx, 800., 460.);
    click_control(cx, Role::Button, UTC);
    let scale = cx.update(|window, _| window.scale_factor());
    let position = assert_window_tree(cx)
        .find(Role::ListBoxOption, "UTC")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    let page = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).navigation.content.offset());
    let before = (page(cx), options(cx));
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., -3.)),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
    assert_eq!(page(cx), before.0);
    assert_ne!(options(cx), before.1);
}

#[gpui::test]
fn a_page_opened_by_its_link_shows_its_tab_after_a_click_elsewhere(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    super::icons::large_text(&paths, 20, None);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 800., 460.);
    click_control(cx, Role::Tab, "Displays");
    view.update_in(cx, |this, window, cx| {
        this.handle_external_navigation(
            ControlRequest::Navigate {
                target: Some("crowbar-studio-settings://storage".into()),
                trial_invitation: None,
            },
            window,
            cx,
        )
    });
    cx.run_until_parked();
    visible(cx, Role::Tab, "Storage");
}

#[gpui::test]
fn a_change_another_program_overtakes_shows_the_zone_the_machine_is_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock {
        overtaken_by: Some("Asia/Kolkata"),
        ..Default::default()
    });
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Button, UTC);
    cx.simulate_input("sweden");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Time zone: Kolkata · 5:30 PM");
    let footer = cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).footer_status());
    assert_eq!(footer, "The time zone is Kolkata.");
}

const TWENTY_FOUR: &str = "Use 24-hour time";

fn twenty_four_hour(cx: &mut VisualTestContext) -> Option<gpui::Toggled> {
    assert_window_tree(cx).find(Role::Switch, TWENTY_FOUR).unwrap().toggled
}

#[gpui::test]
fn the_24_hour_switch_saves_by_click_or_key_and_shows_what_the_saved_choice_is(cx: &mut TestAppContext) {
    use gpui::Toggled::{False, True};
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (saved, updates) = async_channel::unbounded();
    cx.update(|cx| crowbar_ui::time_format::install((), updates, cx));
    let (view, cx) = open(&clock, &dir, cx);
    let asked = |clock: &Clock| clock.saved_format.lock().unwrap().take();
    let deliver = |format, cx: &mut VisualTestContext| {
        saved.try_send(format).unwrap();
        cx.run_until_parked();
    };
    click_control(cx, Role::Tab, "Date & Time");
    assert_eq!(twenty_four_hour(cx), Some(False));

    click_control(cx, Role::Switch, TWENTY_FOUR);
    assert_eq!(asked(&clock), Some(TimeFormat::TwentyFourHour));
    assert_eq!(twenty_four_hour(cx), Some(False), "another program put it back at once");
    visible(cx, Role::Button, UTC);

    deliver(TimeFormat::TwentyFourHour, cx);
    assert_eq!(twenty_four_hour(cx), Some(True));
    visible(cx, Role::Button, "Time zone: UTC · 12:00");
    focused(cx, Role::Switch, TWENTY_FOUR);

    keypress(cx, "space");
    assert_eq!(asked(&clock), Some(TimeFormat::TwelveHour));
    deliver(TimeFormat::TwelveHour, cx);
    assert_eq!(twenty_four_hour(cx), Some(False));
    visible(cx, Role::Button, UTC);

    deliver(TimeFormat::TwentyFourHour, cx);
    assert_eq!(twenty_four_hour(cx), Some(True));
    let footer = cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).footer_status());
    assert_eq!(footer, "The time format is saved.");
    resize(cx, 213., 133.);
    focused(cx, Role::Switch, TWENTY_FOUR);
}

#[gpui::test]
fn a_time_format_that_cannot_be_saved_keeps_the_switch_and_says_why(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock {
        refuse: true,
        ..Default::default()
    });
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Switch, TWENTY_FOUR);
    assert_eq!(twenty_four_hour(cx), Some(gpui::Toggled::False));
    let error = cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).error());
    assert_eq!(error.as_deref(), Some("The disk is full."));
}

const SUGGEST: &str = "Suggest a new time zone when I travel";

fn suggests(cx: &mut VisualTestContext) -> Option<gpui::Toggled> {
    assert_window_tree(cx).find(Role::Switch, SUGGEST).unwrap().toggled
}

#[gpui::test]
fn the_suggestions_switch_saves_by_key_or_click_and_follows_a_change_elsewhere(cx: &mut TestAppContext) {
    use gpui::Toggled::{False, True};
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    let footer =
        |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).footer_status());
    assert_eq!(suggests(cx), Some(True));
    click_control(cx, Role::Switch, SUGGEST);
    assert_eq!((clock.suggestions(), suggests(cx)), (Ok(false), Some(False)));
    focused(cx, Role::Switch, SUGGEST);
    keypress(cx, "space");
    assert_eq!((clock.suggestions(), suggests(cx)), (Ok(true), Some(True)));
    later(&clock, cx);
    assert_eq!(footer(cx), "Time zone suggestions are on.");
    *clock.suggestions.lock().unwrap() = Ok(false);
    later(&clock, cx);
    assert_eq!(suggests(cx), Some(False));
    assert!(!footer(cx).contains("suggestions are"), "{}", footer(cx));
    resize(cx, 213., 133.);
    focused(cx, Role::Switch, SUGGEST);
}

#[gpui::test]
fn a_suggestions_setting_that_cannot_be_read_shows_off_and_turning_it_on_saves_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock {
        suggestions: Mutex::new(Err("damaged".into())),
        ..Default::default()
    });
    let (_, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    assert_eq!(suggests(cx), Some(gpui::Toggled::False));
    click_control(cx, Role::Switch, SUGGEST);
    assert_eq!(clock.suggestions(), Ok(true));
}

#[gpui::test]
fn a_suggestions_change_that_fails_keeps_the_setting_and_says_why(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock {
        refuse: true,
        ..Default::default()
    });
    let (view, cx) = open(&clock, &dir, cx);
    click_control(cx, Role::Tab, "Date & Time");
    click_control(cx, Role::Switch, SUGGEST);
    assert_eq!(suggests(cx), Some(gpui::Toggled::True));
    let error = cx.read(|cx| view.read(cx).pages.active(crate::PageId::DateTime).error());
    assert_eq!(error.as_deref(), Some("The disk is full."));
}
