// SPDX-License-Identifier: MIT

use std::time::Duration;

pub(crate) const HUD_DURATION: Duration = Duration::from_millis(1400);
pub(crate) const ZOOM_STEP: f32 = 1.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    Sheet,
    Prompt,
    Fullscreen,
    Chrome,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Open {
    pub(crate) sheet: bool,
    pub(crate) prompt: bool,
    pub(crate) fullscreen: bool,
    pub(crate) chrome_hidden: bool,
}

impl Open {
    pub(crate) fn top(self) -> Option<Layer> {
        if self.sheet {
            Some(Layer::Sheet)
        } else if self.prompt {
            Some(Layer::Prompt)
        } else if self.fullscreen {
            Some(Layer::Fullscreen)
        } else if self.chrome_hidden {
            Some(Layer::Chrome)
        } else {
            None
        }
    }

    pub(crate) fn without(mut self, layer: Layer) -> Self {
        match layer {
            Layer::Sheet => self.sheet = false,
            Layer::Prompt => self.prompt = false,
            Layer::Fullscreen => self.fullscreen = false,
            Layer::Chrome => self.chrome_hidden = false,
        }
        self
    }

    pub(crate) fn chrome_shown(self) -> bool {
        !self.chrome_hidden && !self.fullscreen
    }
}

#[derive(Debug, Default)]
pub(crate) struct Hud {
    text: Option<String>,
    serial: u64,
}

impl Hud {
    pub(crate) fn show(&mut self, text: impl Into<String>) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.text = Some(text.into());
        self.serial
    }

    pub(crate) fn expire(&mut self, serial: u64) -> bool {
        if serial != self.serial || self.text.is_none() {
            return false;
        }
        self.text = None;
        true
    }

    pub(crate) fn clear(&mut self) {
        self.text = None;
    }

    pub(crate) fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }
}

pub(crate) fn wheel_zooms(precise: bool, ctrl: bool, image: bool) -> bool {
    ctrl || (image && !precise)
}

pub(crate) fn wheel_factor(delta_y: f32, precise: bool) -> f32 {
    if !delta_y.is_finite() {
        return 1.0;
    }
    let steps = if precise {
        (delta_y / 50.0).clamp(-4.0, 4.0)
    } else {
        delta_y.clamp(-1.0, 1.0)
    };
    ZOOM_STEP.powf(steps)
}

pub(crate) fn pinch_factor(delta: f32) -> f32 {
    if delta.is_finite() {
        (1.0 + delta).clamp(0.5, 2.0)
    } else {
        1.0
    }
}

pub(crate) fn anchored_offset(viewport: f32, padding: f32, before: f32, after: f32, pointer: f32, offset: f32) -> f32 {
    let lowest = -(content(viewport, padding, after) - viewport).max(0.0);
    let reachable = |value: f32| {
        if value.is_finite() {
            value.clamp(lowest, 0.0)
        } else {
            0.0
        }
    };
    if ![viewport, padding, before, after, pointer, offset]
        .iter()
        .all(|value| value.is_finite())
        || before <= 0.0
        || after <= 0.0
        || viewport <= 0.0
    {
        return reachable(offset);
    }
    let fraction = (pointer - offset - start(viewport, padding, before)) / before;
    reachable(pointer - start(viewport, padding, after) - fraction * after)
}

fn content(viewport: f32, padding: f32, extent: f32) -> f32 {
    viewport.max(extent + 2.0 * padding.max(0.0))
}

fn start(viewport: f32, padding: f32, extent: f32) -> f32 {
    (content(viewport, padding, extent) - extent) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn open() -> impl Strategy<Value = Open> {
        (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
            |(sheet, prompt, fullscreen, chrome_hidden)| Open {
                sheet,
                prompt,
                fullscreen,
                chrome_hidden,
            },
        )
    }

    fn order(layer: Layer) -> usize {
        match layer {
            Layer::Sheet => 0,
            Layer::Prompt => 1,
            Layer::Fullscreen => 2,
            Layer::Chrome => 3,
        }
    }

    proptest! {
        #[test]
        fn escape_closes_each_open_layer_once_in_order(start in open()) {
            let mut layers = start;
            let mut closed = Vec::new();
            while let Some(layer) = layers.top() {
                prop_assert!(closed.len() < 4, "unwinding must end");
                prop_assert_ne!(layers.without(layer), layers, "a step must close an open layer");
                closed.push(layer);
                layers = layers.without(layer);
            }
            prop_assert_eq!(layers, Open::default());
            let expected = [
                (start.sheet, Layer::Sheet),
                (start.prompt, Layer::Prompt),
                (start.fullscreen, Layer::Fullscreen),
                (start.chrome_hidden, Layer::Chrome),
            ]
            .into_iter()
            .filter_map(|(is_open, layer)| is_open.then_some(layer))
            .collect::<Vec<_>>();
            prop_assert_eq!(&closed, &expected);
            prop_assert!(closed.windows(2).all(|pair| order(pair[0]) < order(pair[1])));
        }

        #[test]
        fn chrome_shows_only_in_a_window_tab_has_not_cleared(layers in open()) {
            prop_assert_eq!(layers.chrome_shown(), !layers.fullscreen && !layers.chrome_hidden);
            if layers.chrome_shown() {
                prop_assert!(!matches!(layers.top(), Some(Layer::Fullscreen | Layer::Chrome)));
            }
        }

        #[test]
        fn only_the_latest_message_expires(count in 1usize..20, expired in 0usize..20) {
            let mut hud = Hud::default();
            let serials = (0..count).map(|i| hud.show(format!("message {i}"))).collect::<Vec<_>>();
            let latest = format!("message {}", count - 1);
            let index = expired % count;
            let hidden = hud.expire(serials[index]);
            prop_assert_eq!(hidden, index == count - 1);
            if hidden {
                prop_assert_eq!(hud.text(), None);
                prop_assert!(!hud.expire(serials[index]), "a message expires once");
            } else {
                prop_assert_eq!(hud.text(), Some(latest.as_str()));
            }
        }

        #[test]
        fn zoom_keeps_the_point_under_the_pointer_or_stays_reachable(
            viewport in 100.0f32..3000.0,
            padding in 0.0f32..40.0,
            before in 1.0f32..20000.0,
            factor in 0.05f32..20.0,
            pointer_fraction in 0.0f32..=1.0,
            offset_fraction in 0.0f32..=1.0,
        ) {
            let after = before * factor;
            let pointer = viewport * pointer_fraction;
            let lowest_before = -(content(viewport, padding, before) - viewport).max(0.0);
            let offset = lowest_before * offset_fraction;
            let result = anchored_offset(viewport, padding, before, after, pointer, offset);
            let lowest_after = -(content(viewport, padding, after) - viewport).max(0.0);
            prop_assert!(result <= 0.0 && result >= lowest_after - 1e-3, "{result} outside {lowest_after}..0");

            let fraction_before = (pointer - offset - start(viewport, padding, before)) / before;
            let raw = pointer - start(viewport, padding, after) - fraction_before * after;
            if raw <= 0.0 && raw >= lowest_after {
                let fraction_after = (pointer - result - start(viewport, padding, after)) / after;
                prop_assert!(
                    (fraction_after - fraction_before).abs() <= 1e-3 * fraction_before.abs().max(1.0),
                    "{fraction_before} moved to {fraction_after}",
                );
            }
            if after + 2.0 * padding <= viewport {
                prop_assert!(result.abs() <= f32::EPSILON, "a picture that fits is centered without scrolling");
            }
        }

        #[test]
        fn unchanged_zoom_keeps_a_reachable_offset(
            viewport in 100.0f32..3000.0,
            padding in 0.0f32..40.0,
            extent in 1.0f32..20000.0,
            pointer_fraction in 0.0f32..=1.0,
            offset_fraction in 0.0f32..=1.0,
        ) {
            let lowest = -(content(viewport, padding, extent) - viewport).max(0.0);
            let offset = lowest * offset_fraction;
            let result = anchored_offset(viewport, padding, extent, extent, viewport * pointer_fraction, offset);
            prop_assert!((result - offset).abs() <= 1e-2 * offset.abs().max(1.0));
        }

        #[test]
        fn wheel_and_pinch_factors_are_bounded_and_directional(delta in -1.0e6f32..1.0e6, precise in any::<bool>()) {
            let factor = wheel_factor(delta, precise);
            prop_assert!(factor.is_finite() && factor > 0.0);
            prop_assert!((ZOOM_STEP.powf(-4.0)..=ZOOM_STEP.powf(4.0)).contains(&factor));
            prop_assert_eq!(factor > 1.0, delta > 0.0);
            let pinch = pinch_factor(delta);
            prop_assert!((0.5..=2.0).contains(&pinch));
        }
    }

    #[test]
    fn invalid_geometry_falls_back_to_a_reachable_offset() {
        for (before, after, pointer) in [
            (0.0, 100.0, 10.0),
            (100.0, 0.0, 10.0),
            (f32::NAN, 100.0, 10.0),
            (100.0, 100.0, f32::INFINITY),
        ] {
            let result = anchored_offset(500.0, 16.0, before, after, pointer, -40.0);
            assert!(result.is_finite() && result <= 0.0);
        }
        assert!((wheel_factor(f32::NAN, true) - 1.0).abs() <= f32::EPSILON);
        assert!((pinch_factor(f32::INFINITY) - 1.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn the_wheel_zooms_pictures_and_scrolls_pages() {
        assert!(wheel_zooms(false, false, true), "a mouse wheel zooms a picture");
        assert!(!wheel_zooms(true, false, true), "a trackpad pans a picture");
        assert!(!wheel_zooms(false, false, false), "the wheel scrolls PDF pages");
        assert!(wheel_zooms(true, true, false) && wheel_zooms(false, true, true));
    }

    #[test]
    fn zooming_in_at_a_corner_keeps_that_corner_under_the_pointer() {
        let viewport = 400.0;
        let after = anchored_offset(viewport, 16.0, 368.0, 736.0, 384.0, 0.0);
        assert!((after - -368.0).abs() < 1e-3, "{after}");
        let back = anchored_offset(viewport, 16.0, 736.0, 368.0, 384.0, after);
        assert!(back.abs() <= f32::EPSILON, "{back}");
    }
}
