// SPDX-License-Identifier: MIT
//! Where the Agent's surface shows and how wide: the drawer at the width the
//! person dragged it to, or a window of its own. Base's launcher service
//! keeps both with the person's other preferences, so they outlast a restart
//! of the machine, and it alone writes them.

pub(crate) use crowbar_protocol::lever::{DrawerColumns, DrawerPlace};

use crate::launcher_client::LauncherClient;

/// The minimum width of a conversation in a split drawer.
pub(crate) const MIN_WIDTH: f32 = 360.;
const COMPACT_WIDTH: f32 = 340.;
/// What the drawer always leaves of the display beside it.
pub(crate) const ROOM_BESIDE: f32 = 120.;
/// How far one press of the width keys moves the drawer's edge.
pub(crate) const STEP: f32 = 48.;
/// The size the Agent's surface asks for as a window, and its least.
pub(crate) const WINDOW_SIZE: (f32, f32) = (1040., 760.);
pub(crate) const WINDOW_MIN: (f32, f32) = (420., 480.);

/// How wide the Agent's surface is on a display with no width set: about a
/// third of it.
pub(crate) fn agent_surface_width(display_width: f32) -> f32 {
    (display_width / 3.).round().max(COMPACT_WIDTH).min(display_width)
}

/// The width nearest `width` the drawer may have on a display.
pub(crate) fn clamp_width(display_width: f32, width: f32) -> f32 {
    let smallest_saved = (f64::from(display_width) * DrawerPlace::MIN_FRACTION).ceil() as f32;
    let least = MIN_WIDTH.max(smallest_saved).min(agent_surface_width(display_width));
    let most = (display_width - ROOM_BESIDE).max(least);
    width.round().clamp(least, most)
}

/// The width the drawer's edge was dragged to: its width at the press, and
/// wider by as far as the pointer has moved left since.
pub(crate) fn dragged_width(width_at_press: f32, moved_right: f32) -> f32 {
    width_at_press - moved_right
}

/// How wide the drawer's display is now: what the window system says of it,
/// or what the summon said where it says nothing a display could be.
pub(crate) fn display_width_now(summoned: f32, reported: Option<f32>) -> f32 {
    reported
        .filter(|width| width.is_finite() && *width >= 1.)
        .map_or(summoned, f32::round)
}

/// How wide the drawer is on a display.
pub(crate) fn drawer_width(display_width: f32, fraction: Option<f64>) -> f32 {
    match fraction {
        Some(fraction) => clamp_width(display_width, display_width * fraction as f32),
        None => agent_surface_width(display_width),
    }
}

/// A width as the part of its display to keep, or none for the third the
/// drawer starts at.
pub(crate) fn fraction_for(display_width: f32, width: f32) -> Option<f64> {
    if display_width <= 0. || (width - agent_surface_width(display_width)).abs() < 0.5 {
        return None;
    }
    Some(f64::from(clamp_width(display_width, width) / display_width))
}

/// Where the place is kept between one summon and the next.
#[derive(Clone, Default)]
pub(crate) enum Keeper {
    /// Nowhere: each start is at the default.
    #[default]
    Nowhere,
    /// The launcher service, with the person's other preferences.
    Launcher(LauncherClient, Saver),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Update {
    place: Option<DrawerPlace>,
    columns: Option<DrawerColumns>,
}

/// Saves places off the thread that draws, one at a time and in the order
/// they were asked for. Of the places that wait while one is being saved
/// only the newest is saved, so what is kept in the end is always the place
/// the person left last.
#[derive(Clone)]
pub(crate) struct Saver {
    places: std::sync::mpsc::Sender<Update>,
    in_flight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Saver {
    fn new(mut save: impl FnMut(Update) + Send + 'static) -> Self {
        let (places, waiting) = std::sync::mpsc::channel::<Update>();
        let in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_counter = std::sync::Arc::clone(&in_flight);
        std::thread::spawn(move || {
            while let Ok(mut update) = waiting.recv() {
                let mut drained = 1usize;
                while let Ok(newer) = waiting.try_recv() {
                    update.place = newer.place.or(update.place);
                    update.columns = newer.columns.or(update.columns);
                    drained += 1;
                }
                save(update);
                worker_counter.fetch_sub(drained, std::sync::atomic::Ordering::Release);
            }
        });
        Saver {
            places,
            in_flight,
            generation,
        }
    }

    fn save(&self, update: Update) {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.in_flight.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if self.places.send(update).is_err() {
            self.in_flight.fetch_sub(1, std::sync::atomic::Ordering::Release);
        }
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::Acquire) > 0
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl Keeper {
    /// Where the shell keeps the place: with the launcher service.
    pub(crate) fn for_shell(launcher: &LauncherClient) -> Self {
        let saving = launcher.clone();
        let saver = Saver::new(move |update| {
            if let Some(place) = update.place
                && let Err(error) = saving.save_drawer_place(place.fraction, place.popped)
            {
                log::warn!("SHELL agent-surface place not kept: {error}");
            }
            if let Some(columns) = update.columns
                && let Err(error) = saving.save_drawer_columns(columns)
            {
                log::warn!("SHELL agent-surface columns not kept: {error}");
            }
        });
        Keeper::Launcher(launcher.clone(), saver)
    }

    /// The place as it was last kept, or the default.
    pub(crate) fn read(&self) -> (DrawerPlace, DrawerColumns) {
        self.try_read().unwrap_or_default()
    }

    /// Re-reads the kept place, returning `None` when there is no backing store
    /// or the launcher service cannot be reached. Unlike [`Self::read`], a
    /// transient launcher error does not masquerade as the default place.
    pub(crate) fn try_read(&self) -> Option<(DrawerPlace, DrawerColumns)> {
        match self {
            Keeper::Nowhere => None,
            Keeper::Launcher(launcher, _) => launcher
                .drawer_place()
                .ok()
                .map(|value| (from_value(&value), DrawerColumns::from_value(&value))),
        }
    }

    /// True while a local save is still being written to the launcher service.
    pub(crate) fn is_saving(&self) -> bool {
        match self {
            Keeper::Launcher(_, saver) => saver.is_saving(),
            Keeper::Nowhere => false,
        }
    }

    /// Monotonic counter incremented on every local save so an overlapping
    /// background read never overwrites a newer local place.
    pub(crate) fn save_generation(&self) -> u64 {
        match self {
            Keeper::Launcher(_, saver) => saver.generation(),
            Keeper::Nowhere => 0,
        }
    }

    /// Keeps the place. The launcher service is asked on a thread of its
    /// own, so a slow answer holds up nothing the person sees, and in the
    /// order the places were left, so the last one left is the one kept.
    pub(crate) fn keep(&self, place: DrawerPlace) {
        match self {
            Keeper::Nowhere => {}
            Keeper::Launcher(_, saver) => saver.save(Update {
                place: Some(place),
                columns: None,
            }),
        }
    }

    pub(crate) fn keep_columns(&self, columns: DrawerColumns) {
        if let Keeper::Launcher(_, saver) = self {
            saver.save(Update {
                place: None,
                columns: Some(columns),
            });
        }
    }
}

/// The place a saved value says, with anything it says wrongly left at the
/// default.
pub(crate) fn from_value(value: &serde_json::Value) -> DrawerPlace {
    DrawerPlace::from_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agents_surface_is_a_third_of_its_display_until_a_width_is_set() {
        assert_eq!(agent_surface_width(1280.), 427.);
        assert_eq!(agent_surface_width(2560.), 853.);
        assert_eq!(agent_surface_width(1024.), 341.);
        assert_eq!(drawer_width(1280., None), 427.);
        assert_eq!(drawer_width(1280., Some(0.5)), 640.);
    }

    #[test]
    fn a_reset_and_each_width_key_respect_the_drawers_actual_limits() {
        for pixels in 1..=16_384 {
            let display = pixels as f32;
            let initial = drawer_width(display, None);
            let min = clamp_width(display, 0.);
            let max = clamp_width(display, display);
            assert!((display.min(340.)..=display).contains(&initial), "{display}: {initial}");
            assert_eq!(clamp_width(display, initial), initial);
            assert_eq!(fraction_for(display, initial), None);
            if min < max {
                assert!(display - max >= ROOM_BESIDE);
            }
            for width in [min, initial, clamp_width(display, display / 2.), max] {
                assert!(clamp_width(display, width - STEP) <= width);
                assert!(clamp_width(display, width + STEP) >= width);
                let saved = fraction_for(display, width);
                assert!(saved.is_none_or(DrawerPlace::is_valid_fraction), "{display}: {width}");
                assert_eq!(drawer_width(display, saved), width);
            }
        }
    }

    #[test]
    fn a_dragged_width_stays_between_the_least_and_what_leaves_room_beside() {
        assert_eq!(clamp_width(1280., 100.), MIN_WIDTH);
        assert_eq!(clamp_width(1280., 5000.), 1280. - ROOM_BESIDE);
        assert_eq!(clamp_width(1280., 900.4), 900.);
        assert_eq!(clamp_width(300., 900.), 300.);
        assert_eq!(drawer_width(1280., Some(0.01)), MIN_WIDTH);
        assert_eq!(drawer_width(1280., Some(1.)), 1160.);
    }

    #[test]
    fn dragging_the_edge_left_widens_the_drawer_by_as_far_as_the_pointer_moved() {
        assert_eq!(dragged_width(427., -200.), 627.);
        assert_eq!(dragged_width(427., 40.), 387.);
        let steps = [-50., -120., -200.].map(|moved| dragged_width(427., moved));
        assert_eq!(steps[2], dragged_width(427., -200.));
        assert_eq!(clamp_width(1280., dragged_width(427., 400.)), MIN_WIDTH);
    }

    #[test]
    fn the_drawers_limit_follows_a_display_that_changed_its_size() {
        let now = display_width_now(1920., Some(1280.));
        assert_eq!(now, 1280.);
        assert_eq!(clamp_width(now, 1800.), 1280. - ROOM_BESIDE);
        assert_eq!(display_width_now(1920., None), 1920.);
        assert_eq!(display_width_now(1920., Some(0.)), 1920.);
        assert_eq!(display_width_now(1920., Some(f32::NAN)), 1920.);
    }

    #[test]
    fn a_width_is_kept_as_a_part_of_the_display_and_the_third_as_nothing() {
        assert_eq!(fraction_for(1280., 427.), None);
        assert_eq!(fraction_for(1280., 640.), Some(0.5));
        assert_eq!(fraction_for(0., 640.), None);
        assert_eq!(drawer_width(2560., fraction_for(1280., 640.)), 1280.);
    }

    #[test]
    fn a_saved_value_is_taken_where_it_is_right_and_left_at_the_default_where_not() {
        let place = from_value(&serde_json::json!({"fraction": 0.5, "popped": true}));
        assert_eq!(
            place,
            DrawerPlace {
                fraction: Some(0.5),
                popped: true
            }
        );
        assert_eq!(from_value(&serde_json::Value::Null), DrawerPlace::default());
        let place = from_value(&serde_json::json!({"fraction": 7, "popped": true}));
        assert_eq!(
            place,
            DrawerPlace {
                fraction: None,
                popped: true
            }
        );
        let nowhere = Keeper::Nowhere;
        nowhere.keep(place);
        assert_eq!(nowhere.read(), Default::default());
        assert_eq!(nowhere.try_read(), None);
    }

    #[test]
    fn places_are_saved_in_order_and_the_last_one_left_is_the_one_kept() {
        use std::{sync::mpsc, time::Duration};
        let wide = |fraction: f64| Update {
            place: Some(DrawerPlace {
                fraction: Some(fraction),
                popped: false,
            }),
            columns: None,
        };
        let (saving, saved) = mpsc::channel();
        let (go, gate) = mpsc::channel::<()>();
        let saver = Saver::new(move |place| {
            let _ = saving.send(place);
            let _ = gate.recv();
        });

        assert_eq!(saver.generation(), 0);
        saver.save(wide(0.3));
        assert_eq!(saver.generation(), 1);
        assert_eq!(saved.recv_timeout(Duration::from_secs(30)), Ok(wide(0.3)));
        saver.save(wide(0.4));
        let columns = DrawerColumns {
            threads: std::num::NonZeroU16::new(314),
            review: None,
        };
        saver.save(Update {
            place: None,
            columns: Some(columns),
        });
        saver.save(wide(0.5));
        saver.save(wide(0.6));
        assert_eq!(saver.generation(), 5);
        go.send(()).unwrap();

        assert_eq!(
            saved.recv_timeout(Duration::from_secs(30)),
            Ok(Update {
                columns: Some(columns),
                ..wide(0.6)
            })
        );
        go.send(()).unwrap();
        drop(saver);
        assert_eq!(
            saved.recv_timeout(Duration::from_secs(30)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn with_no_launcher_service_the_place_is_the_default_and_is_kept_nowhere() {
        let keeper = Keeper::for_shell(&LauncherClient::default());
        assert!(matches!(keeper, Keeper::Launcher(..)));
        assert_eq!(keeper.try_read(), None);
        assert_eq!(keeper.read(), Default::default());
        keeper.keep(DrawerPlace {
            fraction: Some(0.5),
            popped: true,
        });
        assert_eq!(keeper.save_generation(), 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while keeper.is_saving() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(!keeper.is_saving());
        assert_eq!(keeper.read(), Default::default());
    }
}
