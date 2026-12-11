//! A backend with no display: it draws each output with the CPU renderer and
//! keeps the last frame. The tests use it to see what the compositor shows.
//!
//! It decides whether to draw as the TTY backend does on a GPU: from the
//! output's damage, not from the pixels, so the tests count the frames a
//! display would be sent.

use std::{
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use crate::{
    State,
    cursor::PointerImage,
    image::Image,
    model::damage::DamageTracker,
    state::{Backend, Drawn},
    xcursor::CursorImage,
};

/// The cursor currently shown on a headless cursor plane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaneCursor {
    pub image: Image,
    pub hotspot: (i32, i32),
    pub at: (i32, i32),
}

/// Counts and cursor-plane state observed on a [`Headless`] backend with a
/// cursor plane.
#[derive(Default, Clone, Debug)]
pub struct PlaneLog {
    pub frames_drawn: u64,
    pub plane_commits: u64,
    pub plane_uploads: u64,
    pub showing: HashMap<u64, PlaneCursor>,
}

type CursorShown = (Rc<CursorImage>, (i32, i32));

struct ShownCursor {
    ptr: usize,
    cursor: PlaneCursor,
}

struct HeadlessCursorPlane {
    size: (u32, u32),
    showing: HashMap<u64, Option<ShownCursor>>,
    log: Arc<Mutex<PlaneLog>>,
}

#[derive(Default)]
pub struct Headless {
    frames: HashMap<u64, Image>,
    damage: HashMap<u64, DamageTracker>,
    cursor_plane: Option<HeadlessCursorPlane>,
}

impl Headless {
    /// A headless backend with a cursor plane of `size` physical pixels,
    /// mirroring the TTY backend's cursor-plane selection and recording frame
    /// draws and plane updates in `log`.
    pub fn with_cursor_plane(size: (u32, u32), log: Arc<Mutex<PlaneLog>>) -> Self {
        Self {
            frames: HashMap::new(),
            damage: HashMap::new(),
            cursor_plane: Some(HeadlessCursorPlane {
                size,
                showing: HashMap::new(),
                log,
            }),
        }
    }
}

impl Backend for Headless {
    /// A headless output shows any mode it says it has.
    fn set_mode(&mut self, state: &mut State, output: u64, mode: (i32, i32, i32)) -> Result<(), String> {
        state.set_output_mode(output, mode);
        Ok(())
    }

    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        let Some(plane) = self.cursor_plane.as_mut() else {
            let Some(scene) = state.scene(output) else {
                return Drawn::Nothing;
            };
            let tracker = self.damage.entry(output).or_default();
            if !tracker.changes(state, &scene) {
                return Drawn::Nothing;
            }
            let Some(image) = state.render_output(output) else {
                return Drawn::Nothing;
            };
            tracker.damage(state, &scene, 1);
            self.frames.insert(output, image);
            return Drawn::Sent;
        };

        let on_plane: Option<Option<CursorShown>> = match state.pointer_image(output) {
            PointerImage::Own { cursor, at }
                if cursor.image.width as u32 <= plane.size.0 && cursor.image.height as u32 <= plane.size.1 =>
            {
                Some(Some((cursor, at)))
            }
            PointerImage::None => Some(None),
            _ => None,
        };
        let scene = if on_plane.is_some() {
            state.scene(output)
        } else {
            state.scene_with_cursor(output)
        };
        let Some(scene) = scene else {
            return Drawn::Nothing;
        };
        let tracker = self.damage.entry(output).or_default();
        let frame_changed = tracker.changes(state, &scene);
        if frame_changed {
            let image = state.draw_scene(&scene);
            tracker.damage(state, &scene, 1);
            self.frames.insert(output, image);
        }
        let wanted = on_plane.flatten();
        let current = plane.showing.get(&output).and_then(Option::as_ref);
        let same_image = match (current, wanted.as_ref()) {
            (Some(c), Some((w, _))) => {
                c.ptr == Rc::as_ptr(w) as usize && c.cursor.image == w.image && c.cursor.hotspot == w.hotspot
            }
            _ => false,
        };
        let plane_same = match (current, wanted.as_ref()) {
            (None, None) => true,
            (Some(c), Some((_, w_at))) => same_image && c.cursor.at == *w_at,
            _ => false,
        };
        if !frame_changed && plane_same {
            return Drawn::Nothing;
        }
        let uploaded = wanted.is_some() && !same_image;
        let mut log = plane.log.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if frame_changed {
            log.frames_drawn += 1;
        }
        if !plane_same {
            log.plane_commits += 1;
            if uploaded {
                log.plane_uploads += 1;
            }
            let next = wanted.as_ref().map(|(c, at)| ShownCursor {
                ptr: Rc::as_ptr(c) as usize,
                cursor: PlaneCursor {
                    image: c.image.clone(),
                    hotspot: c.hotspot,
                    at: *at,
                },
            });
            if let Some(shown) = &next {
                log.showing.insert(output, shown.cursor.clone());
            } else {
                log.showing.remove(&output);
            }
            plane.showing.insert(output, next);
        }
        Drawn::Sent
    }
}
