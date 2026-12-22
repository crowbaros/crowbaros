use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::date_time::ClockBackend;
use crowbar_actions::time_zone::{ClockStatus, CurrentZone, Zone};
use crowbar_protocol::settings::{ControlRequest, TIME_ZONE_PICKER};
use crowbar_ui::{assert_window_tree, bind_text_input_keys};
use gpui::{Role, TestAppContext, VisualTestContext};
use std::sync::{Arc, Mutex};

const NOON: i64 = 1_797_940_800;

pub(super) struct Clock {
    zone: Mutex<Option<String>>,
    refuse: bool,
    sync: Mutex<Result<ClockStatus, String>>,
    asked: Mutex<Vec<String>>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            zone: Mutex::new(Some("UTC".into())),
            refuse: false,
            sync: Mutex::new(Ok(ClockStatus {
                synced: true,
                last_sync: Some(NOON - 180),
            })),
            asked: Mutex::default(),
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
        NOON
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
        Ok(places())
    }

    fn sync(&self) -> Result<ClockStatus, String> {
        self.sync.lock().unwrap().clone()
    }

    fn set_zone(&self, zone: &str) -> Result<(), String> {
        self.asked.lock().unwrap().push(zone.into());
        if self.refuse {
            return Err("The root helper did not answer.".into());
        }
        *self.zone.lock().unwrap() = Some(zone.into());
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

const UTC: &str = "Time zone: UTC · 12:00";
const STOCKHOLM: &str = "Time zone: Stockholm · 13:00";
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
