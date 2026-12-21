use std::collections::BTreeMap;

use crate::{geometry::Rect, model::scene::FRAME_WIDTH};

const FULL: u16 = 10_000;
const MAX_APPS: usize = 128;
const STEP: i32 = 32;
pub(crate) const GUIDE_ID: &str = "com.crowbaros.StudioSettings.PlacementGuide";

/// The app ID of Lever Settings, which Fulcrum opens centred on the display
/// the pointer is on, in the room the Agent's drawer leaves
/// beside it. Where it does not fit there, Fulcrum asks the shell to put the
/// drawer away, so the window is never under it.
pub const LEVER_SETTINGS_APP_ID: &str = "com.crowbaros.LeverSettings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) x_bp: u16,
    pub(crate) y_bp: u16,
    pub(crate) width_bp: u16,
    pub(crate) height_bp: u16,
    pub(crate) apply_size: bool,
}

impl Placement {
    pub(crate) fn new(x_bp: u16, y_bp: u16, width_bp: u16, height_bp: u16, apply_size: bool) -> Result<Self, String> {
        if width_bp == 0
            || height_bp == 0
            || x_bp.saturating_add(width_bp) > FULL
            || y_bp.saturating_add(height_bp) > FULL
        {
            return Err("placement must be a positive rectangle within 0..=10000 basis points".into());
        }
        Ok(Self {
            x_bp,
            y_bp,
            width_bp,
            height_bp,
            apply_size,
        })
    }

    pub(crate) fn capture(relative: Rect, area: Rect) -> Self {
        let (x_bp, width_bp) = capture_axis(relative.x, relative.width, area.width);
        let (y_bp, height_bp) = capture_axis(relative.y, relative.height, area.height);
        Self {
            x_bp,
            y_bp,
            width_bp,
            height_bp,
            apply_size: true,
        }
    }

    pub(crate) fn resolve(self, area: Rect) -> Rect {
        let (x, width) = resolve_axis(self.x_bp, self.width_bp, area.width);
        let (y, height) = resolve_axis(self.y_bp, self.height_bp, area.height);
        Rect::new(area.x.saturating_add(x), area.y.saturating_add(y), width, height)
    }
}

fn resolve_axis(start: u16, size: u16, extent: i32) -> (i32, i32) {
    let extent = extent.max(1);
    let pixels = |bp| ((i64::from(extent) * i64::from(bp) + 5000) / 10_000) as i32;
    let size = pixels(size).clamp(1, extent);
    (pixels(start).min(extent - size), size)
}

fn capture_axis(start: i32, size: i32, extent: i32) -> (u16, u16) {
    let extent = i64::from(extent.max(1));
    let bp = |pixels: i32| ((i64::from(pixels.max(0)) * 10_000 + extent / 2) / extent).min(10_000) as u16;
    let size = bp(size).max(1);
    (bp(start).min(FULL - size), size)
}

pub(crate) fn outer_frame(content: Rect, bar: i32) -> Rect {
    let outer = crate::model::frame::outer(content, bar);
    Rect::new(
        outer.x.saturating_sub(FRAME_WIDTH),
        outer.y.saturating_sub(FRAME_WIDTH),
        outer.width.saturating_add(2 * FRAME_WIDTH),
        outer.height.saturating_add(2 * FRAME_WIDTH),
    )
}

pub(crate) fn content_origin(slot: (i32, i32), bar: i32) -> (i32, i32) {
    (
        slot.0.saturating_add(FRAME_WIDTH),
        slot.1.saturating_add(FRAME_WIDTH).saturating_add(bar),
    )
}

pub(crate) fn content_size(outer: Rect, bar: i32, bounds: Rect, min: (i32, i32), max: (i32, i32)) -> (i32, i32) {
    (
        opening_axis(outer.width - 2 * FRAME_WIDTH, bounds.width, min.0, max.0),
        opening_axis(outer.height - 2 * FRAME_WIDTH - bar, bounds.height, min.1, max.1),
    )
}

/// Shrinks `dim` to `limit` when it overflows, honouring the client's `min`
/// and `max` hints and never growing a dimension that already fits or exceeds
/// `dim`.
pub(crate) fn fit_axis(dim: i32, limit: i32, min: i32, max: i32) -> i32 {
    if dim <= limit {
        return dim;
    }
    let fitted = if max > 0 { limit.min(max) } else { limit };
    fitted.max(min).max(1).min(dim)
}

fn opening_axis(requested: i32, limit: i32, min: i32, max: i32) -> i32 {
    let wanted = if max > 0 { requested.min(max) } else { requested };
    fit_axis(wanted.max(min).max(1), limit, min, max)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppRule {
    Custom(Placement),
    AppDefault,
}

#[derive(Default)]
pub(crate) struct WindowPlacementConfig {
    global: Option<Placement>,
    apps: BTreeMap<String, AppRule>,
}

pub(crate) fn is_guide(app_id: &str) -> bool {
    app_id
        .strip_prefix(GUIDE_ID)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('.'))
}

impl WindowPlacementConfig {
    pub(crate) fn global(&self) -> Option<Placement> {
        self.global
    }

    pub(crate) fn apps(&self) -> &BTreeMap<String, AppRule> {
        &self.apps
    }

    pub(crate) fn set_global(&mut self, placement: Option<Placement>) {
        self.global = placement;
    }

    pub(crate) fn set_app(&mut self, app_id: &str, rule: Option<AppRule>) -> Result<(), String> {
        if app_id.is_empty()
            || app_id.len() > 255
            || !app_id
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
        {
            return Err("app_id must be 1..=255 printable ASCII characters without quotes or backslashes".into());
        }
        if let Some(rule) = rule {
            if app_id == LEVER_SETTINGS_APP_ID || is_guide(app_id) {
                return Err("this window uses its own placement and cannot have an app override".into());
            }
            if self.apps.len() >= MAX_APPS && !self.apps.contains_key(app_id) {
                return Err("at most 128 app overrides are supported".into());
            }
            self.apps.insert(app_id.to_owned(), rule);
        } else {
            self.apps.remove(app_id);
        }
        Ok(())
    }

    pub(crate) fn opening(&self, app_id: &str) -> Option<Placement> {
        if is_guide(app_id) {
            let target = match app_id[GUIDE_ID.len()..].strip_prefix('.') {
                None => self.global,
                Some(app) => match self.apps.get(app) {
                    Some(AppRule::Custom(p)) => Some(*p),
                    _ => None,
                },
            };
            return Some(Placement {
                apply_size: true,
                ..target.unwrap_or(Placement {
                    x_bp: 2000,
                    y_bp: 1500,
                    width_bp: 6000,
                    height_bp: 7000,
                    apply_size: true,
                })
            });
        }
        match self.apps.get(app_id) {
            Some(AppRule::Custom(p)) => Some(*p),
            Some(AppRule::AppDefault) => None,
            None => self.global,
        }
    }
}

fn direction(first: i32, low: i32, high: i32) -> i32 {
    if high.saturating_sub(first) >= STEP {
        STEP
    } else if first.saturating_sub(low) >= STEP {
        -STEP
    } else {
        0
    }
}

pub(crate) fn choose_slot(desired: (i32, i32), size: (i32, i32), area: Rect, occupied: &[(i32, i32)]) -> (i32, i32) {
    let end = |start: i32, extent: i32, size: i32| start.saturating_add(extent.saturating_sub(size.max(1)).max(0));
    let right = end(area.x, area.width, size.0);
    let bottom = end(area.y, area.height, size.1);
    let base = (desired.0.clamp(area.x, right), desired.1.clamp(area.y, bottom));
    let dx = direction(base.0, area.x, right);
    let dy = direction(base.1, area.y, bottom);
    let mut slot = base;
    while occupied
        .iter()
        .any(|&(x, y)| x.abs_diff(slot.0) < 16 && y.abs_diff(slot.1) < 16)
    {
        let (Some(x), Some(y)) = (slot.0.checked_add(dx), slot.1.checked_add(dy)) else {
            return base;
        };
        if (x, y) == slot || !(area.x..=right).contains(&x) || !(area.y..=bottom).contains(&y) {
            return base;
        }
        slot = (x, y);
    }
    slot
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// On either axis, every valid basis-point interval resolves inside any
    /// positive logical extent. No unwind bounds or stubs.
    #[kani::proof]
    fn resolved_interval_fits() {
        let (start, size, extent): (u16, u16, i32) = kani::any();
        kani::assume(extent > 0 && size > 0 && u32::from(start) + u32::from(size) <= 10_000);
        let (origin, length) = resolve_axis(start, size, extent);
        assert!(origin >= 0 && length > 0 && origin + length <= extent);
    }

    /// For any requested content dimension, positive limit and consistent
    /// nonnegative hints, respect both hints and fit when the minimum fits.
    /// No unwind bounds or stubs.
    #[kani::proof]
    fn hints_bound_opening_size() {
        let (requested, limit, min, max): (i32, i32, i32, i32) = kani::any();
        kani::assume(limit > 0 && min >= 0 && (max == 0 || max >= min));
        let result = opening_axis(requested, limit, min, max);
        assert!(result > 0 && result >= min && (max == 0 || result <= max));
        assert!(result <= limit || result == min);
    }

    /// On any fitting axis of a usable display, the opening content and frame
    /// fit for any positive outer size and any feasible client hints. The two
    /// frame edges take four pixels and a titlebar takes zero or thirty.
    /// No unwind bounds or stubs.
    #[kani::proof]
    fn content_and_decorations_fit() {
        let (extent, outer, min, max): (i32, i32, i32, i32) = kani::any();
        let bar = if kani::any() { 0 } else { 30 };
        kani::assume(extent > 4 + bar && outer > 0 && outer <= extent);
        let available = extent - 4 - bar;
        kani::assume(min >= 0 && min <= available && (max == 0 || max >= min));
        let size = content_size(
            Rect::new(0, 0, 1, outer),
            bar,
            Rect::new(2, bar + 2, 1, available),
            (0, min),
            (0, max),
        );
        let (x, y) = content_origin((0, 0), bar);
        let frame = outer_frame(Rect::new(x, y, size.0, size.1), bar);
        assert!(x == 2 && y == bar + 2 && frame.x == 0);
        assert!(size.1 > 0 && size.1 >= min && (max == 0 || size.1 <= max));
        assert!(frame.y == 0 && frame.height == size.1 + 4 + bar && frame.height <= extent);
    }

    /// With a single other window at any signed coordinates and an in-bounds
    /// default on any logical display, choose the default iff free or there
    /// is no step. Otherwise step exactly 32 on each available axis. At most
    /// two candidate visits and one occupied window, no stubs.
    #[kani::proof]
    #[kani::unwind(3)]
    fn first_free_slot_or_edge_flip() {
        let (x, y, right, bottom, ox, oy): (i32, i32, i32, i32, i32, i32) = kani::any();
        kani::assume(0 <= x && x <= right && right < i32::MAX);
        kani::assume(0 <= y && y <= bottom && bottom < i32::MAX);
        let result = choose_slot((x, y), (1, 1), Rect::new(0, 0, right + 1, bottom + 1), &[(ox, oy)]);
        let expected = |at: i32, end: i32| {
            if at <= end - 32 {
                at + 32
            } else if at >= 32 {
                at - 32
            } else {
                at
            }
        };
        if (i64::from(ox) - i64::from(x)).abs() < 16 && (i64::from(oy) - i64::from(y)).abs() < 16 {
            assert_eq!(result, (expected(x, right), expected(y, bottom)));
        } else {
            assert_eq!(result, (x, y));
        }
        assert!(result.0 >= 0 && result.0 <= right && result.1 >= 0 && result.1 <= bottom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_basis_points_reproduce_frame_edges_after_a_move_on_either_axis() {
        for extent in [1, 2, 27, 420, 641, 800, 1280, 1440, 1920, 2560, 3840, 7680, 10_000] {
            for size in 1..=extent {
                for at in [0, (extent - size) / 2, extent - size] {
                    let (start, width) = capture_axis(at, size, extent);
                    assert!(width > 0 && start + width <= 10_000);
                    assert_eq!(resolve_axis(start, width, extent), (at, size));
                }
            }
        }
        assert_eq!(capture_axis(i32::MIN, i32::MAX, 1000), (0, 10000));
        assert_eq!(capture_axis(i32::MAX, 1, i32::MAX), (9999, 1));
    }

    #[test]
    fn stagger_backfills_every_hole_then_wraps_without_partial_steps() {
        for (dx, dy) in [(32, 32), (32, -32), (-32, 32), (-32, -32), (0, -32), (32, 0)] {
            for count in 1..=32 {
                let extent = count * 32 + 17;
                let area = Rect::new(
                    -400,
                    31,
                    if dx == 0 { 100 } else { 100 + extent },
                    if dy == 0 { 100 } else { 100 + extent },
                );
                let base = (
                    area.x + if dx < 0 { extent } else { 0 },
                    area.y + if dy < 0 { extent } else { 0 },
                );
                let slots: Vec<_> = (0..=count).map(|i| (base.0 + dx * i, base.1 + dy * i)).collect();
                assert_eq!(choose_slot(base, (100, 100), area, &slots), base);
                for (index, &expected) in slots.iter().enumerate() {
                    let mut occupied = slots.clone();
                    occupied.swap_remove(index);
                    assert_eq!(choose_slot(base, (100, 100), area, &occupied), expected);
                }
            }
        }
    }

    #[test]
    fn custom_opt_out_inherit_and_guide_size_stay_distinct() {
        let mut config = WindowPlacementConfig::default();
        let saved = Placement::new(1000, 2000, 3000, 4000, false).unwrap();
        assert_eq!(
            config.opening(GUIDE_ID).unwrap().resolve(Rect::new(25, 50, 1000, 800)),
            Rect::new(225, 170, 600, 560)
        );
        config.set_global(Some(saved));
        assert_eq!(config.opening("org.example.Editor"), Some(saved));
        assert_eq!(
            config.opening(GUIDE_ID),
            Some(Placement {
                apply_size: true,
                ..saved
            })
        );
        config.set_app("org.example.Editor", Some(AppRule::AppDefault)).unwrap();
        assert_eq!(config.opening("org.example.Editor"), None);
        let custom = Placement::new(0, 0, 5000, 10000, true).unwrap();
        config
            .set_app("org.example.Editor", Some(AppRule::Custom(custom)))
            .unwrap();
        assert_eq!(config.opening("org.example.Editor"), Some(custom));
        assert_eq!(config.opening(&format!("{GUIDE_ID}.org.example.Editor")), Some(custom));
        config.set_app("org.example.Editor", None).unwrap();
        assert_eq!(config.opening("org.example.Editor"), Some(saved));
    }
}
