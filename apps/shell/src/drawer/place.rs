// SPDX-License-Identifier: MIT
//! Where the Agent's surface shows and how wide: the drawer at the width the
//! person dragged it to, or a window of its own. On Base the launcher service
//! keeps both with the person's other preferences, so they outlast a restart
//! of the machine. With no launcher service, as in a same-user session, the
//! shell keeps them beside the active thread in its runtime directory.

use std::path::{Path, PathBuf};

use crate::launcher_client::LauncherClient;

/// The narrowest the person can drag the drawer.
pub const MIN_WIDTH: f32 = 360.;
/// What the drawer always leaves of the display beside it.
pub const ROOM_BESIDE: f32 = 120.;
/// How far one press of the width keys moves the drawer's edge.
pub const STEP: f32 = 48.;
/// The size the Agent's surface asks for as a window, and its least.
pub const WINDOW_SIZE: (f32, f32) = (1040., 760.);
pub const WINDOW_MIN: (f32, f32) = (420., 480.);
/// The app ID of the Agent's surface as a window. Fulcrum takes a window
/// with it for the Agent's surface only from the shell.
pub const WINDOW_APP_ID: &str = "com.crowbaros.Agent";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawerPlace {
    /// The drawer's width as a part of its display's, once the person has
    /// set one. A third until then.
    pub fraction: Option<f32>,
    /// The surface shows as a window of its own, not as the drawer.
    pub popped: bool,
}

/// How wide the Agent's surface is on a display with no width set: about a
/// third of it.
pub fn agent_surface_width(display_width: f32) -> f32 {
    (display_width / 3.).round()
}

/// The width nearest `width` the drawer may have on a display.
pub fn clamp_width(display_width: f32, width: f32) -> f32 {
    let least = MIN_WIDTH.min(display_width);
    let most = (display_width - ROOM_BESIDE).max(least);
    width.round().clamp(least, most)
}

/// The width the drawer's edge was dragged to: its width at the press, and
/// wider by as far as the pointer has moved left since.
pub fn dragged_width(width_at_press: f32, moved_right: f32) -> f32 {
    width_at_press - moved_right
}

/// How wide the drawer's display is now: what the window system says of it,
/// or what the summon said where it says nothing a display could be.
pub fn display_width_now(summoned: f32, reported: Option<f32>) -> f32 {
    reported
        .filter(|width| width.is_finite() && *width >= 1.)
        .map_or(summoned, f32::round)
}

/// How wide the drawer is on a display.
pub fn drawer_width(display_width: f32, fraction: Option<f32>) -> f32 {
    match fraction {
        Some(fraction) => clamp_width(display_width, display_width * fraction),
        None => agent_surface_width(display_width),
    }
}

/// A width as the part of its display to keep, or none for the third the
/// drawer starts at.
pub fn fraction_for(display_width: f32, width: f32) -> Option<f32> {
    if display_width <= 0. || (width - agent_surface_width(display_width)).abs() < 0.5 {
        return None;
    }
    Some(clamp_width(display_width, width) / display_width)
}

/// Where the shell keeps the place.
pub fn path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir| PathBuf::from(dir).join("crowbaros-shell").join("drawer-place"))
}

/// Where the place is kept between one summon and the next.
#[derive(Clone, Default)]
pub enum Keeper {
    /// Nowhere: each start is at the default.
    #[default]
    Nowhere,
    /// A file of the shell's own.
    File(PathBuf),
    /// The launcher service, with the person's other preferences.
    Launcher(LauncherClient, Saver),
}

/// Saves places off the thread that draws, one at a time and in the order
/// they were asked for. Of the places that wait while one is being saved
/// only the newest is saved, so what is kept in the end is always the place
/// the person left last.
#[derive(Clone)]
pub struct Saver {
    places: std::sync::mpsc::Sender<DrawerPlace>,
    in_flight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Saver {
    pub fn new(mut save: impl FnMut(DrawerPlace) + Send + 'static) -> Self {
        let (places, waiting) = std::sync::mpsc::channel::<DrawerPlace>();
        let in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_counter = std::sync::Arc::clone(&in_flight);
        std::thread::spawn(move || {
            while let Ok(mut place) = waiting.recv() {
                let mut drained = 1usize;
                while let Ok(newer) = waiting.try_recv() {
                    place = newer;
                    drained += 1;
                }
                save(place);
                worker_counter.fetch_sub(drained, std::sync::atomic::Ordering::Release);
            }
        });
        Saver {
            places,
            in_flight,
            generation,
        }
    }

    pub fn save(&self, place: DrawerPlace) {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.in_flight.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if self.places.send(place).is_err() {
            self.in_flight.fetch_sub(1, std::sync::atomic::Ordering::Release);
        }
    }

    pub fn is_saving(&self) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::Acquire) > 0
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl Keeper {
    /// Where the shell keeps the place: with the launcher service where
    /// there is one, and in its runtime directory otherwise.
    pub fn for_shell(launcher: &LauncherClient) -> Self {
        if launcher.is_configured() {
            let saving = launcher.clone();
            let saver = Saver::new(move |place| {
                if let Err(error) = saving.save_drawer_place(place.fraction, place.popped) {
                    log::warn!("SHELL agent-surface place not kept: {error}");
                }
            });
            Keeper::Launcher(launcher.clone(), saver)
        } else {
            path().map_or(Keeper::Nowhere, Keeper::File)
        }
    }

    /// The place as it was last kept, or the default.
    pub fn read(&self) -> DrawerPlace {
        self.try_read().unwrap_or_default()
    }

    /// Re-reads the kept place, returning `None` when there is no backing store
    /// or the launcher service cannot be reached. Unlike [`Self::read`], a
    /// transient launcher error does not masquerade as the default place.
    pub fn try_read(&self) -> Option<DrawerPlace> {
        match self {
            Keeper::Nowhere => None,
            Keeper::File(path) => Some(read(Some(path))),
            Keeper::Launcher(launcher, _) => launcher.drawer_place().ok().map(|value| from_value(&value)),
        }
    }

    /// True while a local save is still being written to the launcher service.
    pub fn is_saving(&self) -> bool {
        match self {
            Keeper::Launcher(_, saver) => saver.is_saving(),
            Keeper::Nowhere | Keeper::File(_) => false,
        }
    }

    /// Monotonic counter incremented on every local save so an overlapping
    /// background read never overwrites a newer local place.
    pub fn save_generation(&self) -> u64 {
        match self {
            Keeper::Launcher(_, saver) => saver.generation(),
            Keeper::Nowhere | Keeper::File(_) => 0,
        }
    }

    /// Keeps the place. The launcher service is asked on a thread of its
    /// own, so a slow answer holds up nothing the person sees, and in the
    /// order the places were left, so the last one left is the one kept.
    pub fn keep(&self, place: DrawerPlace) {
        match self {
            Keeper::Nowhere => {}
            Keeper::File(path) => write(Some(path), place),
            Keeper::Launcher(_, saver) => saver.save(place),
        }
    }
}

pub fn read(path: Option<&Path>) -> DrawerPlace {
    let Some(value) = path
        .and_then(|path| crowbar_fs::read_regular_bounded(path, 4096).ok())
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
    else {
        return DrawerPlace::default();
    };
    from_value(&value)
}

/// The place a saved value says, with anything it says wrongly left at the
/// default.
pub fn from_value(value: &serde_json::Value) -> DrawerPlace {
    DrawerPlace {
        fraction: value
            .get("fraction")
            .and_then(serde_json::Value::as_f64)
            .map(|f| f as f32)
            .filter(|f| f.is_finite() && (0.05..=1.).contains(f)),
        popped: value
            .get("popped")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

pub fn write(path: Option<&Path>, place: DrawerPlace) {
    let Some(path) = path else {
        return;
    };
    let body = serde_json::json!({ "fraction": place.fraction, "popped": place.popped }).to_string();
    let _ = crowbar_fs::write_private_atomic(path, body.as_bytes());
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
    fn a_dragged_width_stays_between_the_least_and_what_leaves_room_beside() {
        assert_eq!(clamp_width(1280., 100.), MIN_WIDTH);
        assert_eq!(clamp_width(1280., 5000.), 1280. - ROOM_BESIDE);
        assert_eq!(clamp_width(1280., 900.4), 900.);
        // A display narrower than the least: the drawer is as wide as it.
        assert_eq!(clamp_width(300., 900.), 300.);
        assert_eq!(drawer_width(1280., Some(0.01)), MIN_WIDTH);
        assert_eq!(drawer_width(1280., Some(1.)), 1160.);
    }

    #[test]
    fn dragging_the_edge_left_widens_the_drawer_by_as_far_as_the_pointer_moved() {
        assert_eq!(dragged_width(427., -200.), 627.);
        assert_eq!(dragged_width(427., 40.), 387.);
        // Each move is measured from the press, so one far move and many
        // small ones to the same place give the same width.
        let steps = [-50., -120., -200.].map(|moved| dragged_width(427., moved));
        assert_eq!(steps[2], dragged_width(427., -200.));
        assert_eq!(clamp_width(1280., dragged_width(427., 400.)), MIN_WIDTH);
    }

    #[test]
    fn the_drawers_limit_follows_a_display_that_changed_its_size() {
        // The display went from 1920 to 1280 wide while the drawer was up:
        // the widest the drawer may be is from the display as it is now.
        let now = display_width_now(1920., Some(1280.));
        assert_eq!(now, 1280.);
        assert_eq!(clamp_width(now, 1800.), 1280. - ROOM_BESIDE);
        // With nothing reported, or nothing a display could be, the width
        // the summon said stands.
        assert_eq!(display_width_now(1920., None), 1920.);
        assert_eq!(display_width_now(1920., Some(0.)), 1920.);
        assert_eq!(display_width_now(1920., Some(f32::NAN)), 1920.);
    }

    #[test]
    fn a_width_is_kept_as_a_part_of_the_display_and_the_third_as_nothing() {
        assert_eq!(fraction_for(1280., 427.), None);
        assert_eq!(fraction_for(1280., 640.), Some(0.5));
        assert_eq!(fraction_for(0., 640.), None);
        // On another display the same part gives the same share.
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
        // Nothing saved, as the launcher service says it.
        assert_eq!(from_value(&serde_json::Value::Null), DrawerPlace::default());
        // A width that is no part of a display is dropped; the rest stands.
        let place = from_value(&serde_json::json!({"fraction": 7, "popped": true}));
        assert_eq!(
            place,
            DrawerPlace {
                fraction: None,
                popped: true
            }
        );
        // With no launcher service and no file, nothing is kept or read.
        let nowhere = Keeper::Nowhere;
        nowhere.keep(place);
        assert_eq!(nowhere.read(), DrawerPlace::default());
        assert_eq!(nowhere.try_read(), None);
    }

    #[test]
    fn places_are_saved_in_order_and_the_last_one_left_is_the_one_kept() {
        use std::{sync::mpsc, time::Duration};
        let wide = |fraction: f32| DrawerPlace {
            fraction: Some(fraction),
            popped: false,
        };
        let (saving, saved) = mpsc::channel();
        let (go, gate) = mpsc::channel::<()>();
        let saver = Saver::new(move |place| {
            let _ = saving.send(place);
            let _ = gate.recv();
        });

        // The first save is slow. Three more widths are left while it runs.
        assert_eq!(saver.generation(), 0);
        saver.save(wide(0.3));
        assert_eq!(saver.generation(), 1);
        assert_eq!(saved.recv_timeout(Duration::from_secs(5)), Ok(wide(0.3)));
        saver.save(wide(0.4));
        saver.save(wide(0.5));
        saver.save(wide(0.6));
        assert_eq!(saver.generation(), 4);
        go.send(()).unwrap();

        // The next save is the last width left, and no older one follows it.
        assert_eq!(saved.recv_timeout(Duration::from_secs(5)), Ok(wide(0.6)));
        go.send(()).unwrap();
        assert!(saved.recv_timeout(Duration::from_millis(150)).is_err());
    }

    #[test]
    fn the_place_is_read_back_as_it_was_written_and_a_bad_file_is_the_default() {
        let dir = std::env::temp_dir().join(format!("crowbaros-drawer-place-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("drawer-place");
        assert_eq!(read(Some(&file)), DrawerPlace::default());
        let place = DrawerPlace {
            fraction: Some(0.5),
            popped: true,
        };
        write(Some(&file), place);
        assert_eq!(read(Some(&file)), place);
        std::fs::write(&file, br#"{"fraction": 40, "popped": "yes"}"#).unwrap();
        assert_eq!(read(Some(&file)), DrawerPlace::default());
        std::fs::write(&file, b"not json").unwrap();
        assert_eq!(read(Some(&file)), DrawerPlace::default());
        assert_eq!(read(None), DrawerPlace::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
