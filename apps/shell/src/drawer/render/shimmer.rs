// SPDX-License-Identifier: MIT
use std::ops::Range;
use std::time::Duration;

use gpui::{AnyElement, HighlightStyle, IntoElement, StyledText, rgb};

use super::style;
use crate::theme::Palette;

pub(crate) const SHIMMER_CYCLE_MS: u128 = 1800;
pub(crate) const SHIMMER_TICK_MS: u64 = 50;
const WAVE_HALF_WIDTH: f32 = 0.24;
const MAX_SHIMMER_BUCKETS: usize = 36;

/// Returns `true` only when a live shimmering status row is visible in an open,
/// reachable drawer and reduced motion is off.
pub(crate) fn shimmer_should_tick(drawer_up: bool, has_live_row: bool, reduced_motion: bool, reachable: bool) -> bool {
    drawer_up && has_live_row && !reduced_motion && reachable
}

/// Computes the normalized shimmer phase in `[0.0, 1.0)` from elapsed animation
/// time, returning `None` when reduced motion is active.
pub(crate) fn shimmer_phase_for_elapsed(elapsed: Duration, reduced_motion: bool) -> Option<f32> {
    if reduced_motion {
        return None;
    }
    let ms = elapsed.as_millis() % SHIMMER_CYCLE_MS;
    Some(ms as f32 / SHIMMER_CYCLE_MS as f32)
}

/// Smooth left-to-right raised-cosine brightness weight in `[0.0, 1.0]` for a
/// normalized horizontal `position` in `[0.0, 1.0]` at wave `phase`.
pub(crate) fn shimmer_weight(phase: f32, position: f32) -> f32 {
    let center = -WAVE_HALF_WIDTH + phase.rem_euclid(1.0) * (1.0 + 2.0 * WAVE_HALF_WIDTH);
    let dist = (position - center).abs();
    if dist >= WAVE_HALF_WIDTH {
        0.0
    } else {
        f32::midpoint(1.0, (std::f32::consts::PI * dist / WAVE_HALF_WIDTH).cos())
    }
}

/// Icon color for a live shimmering row: sweeps softly from `p.muted` toward
/// `p.text` at the left edge, or stays steady `p.muted` under reduced motion.
pub(crate) fn shimmer_icon_color(p: Palette, phase: Option<f32>) -> u32 {
    match phase {
        Some(phase) => style::mix(p.muted, p.text, shimmer_weight(phase, 0.0) * 0.85),
        None => p.muted,
    }
}

/// Per-range brightness highlights for a live shimmering label using only the
/// muted-to-foreground palette ramp (no accent noise).
pub(crate) fn shimmer_highlights(text: &str, p: Palette, phase: Option<f32>) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(phase) = phase else {
        return Vec::new();
    };
    let char_starts: Vec<usize> = text.char_indices().map(|(ix, _)| ix).collect();
    let total = char_starts.len();
    if total == 0 {
        return Vec::new();
    }
    let buckets = total.min(MAX_SHIMMER_BUCKETS);
    let mut runs = Vec::with_capacity(buckets);
    for bucket in 0..buckets {
        let start_char = bucket * total / buckets;
        let end_char = ((bucket + 1) * total / buckets).max(start_char + 1).min(total);
        if start_char >= end_char {
            continue;
        }
        let start_byte = char_starts[start_char];
        let end_byte = if end_char < total {
            char_starts[end_char]
        } else {
            text.len()
        };
        let pos = if buckets <= 1 {
            0.5
        } else {
            (bucket as f32 + 0.5) / buckets as f32
        };
        let weight = shimmer_weight(phase, pos);
        let color = style::mix(p.muted, p.text, weight * 0.92);
        runs.push((
            start_byte..end_byte,
            HighlightStyle {
                color: Some(rgb(color).into()),
                ..Default::default()
            },
        ));
    }
    runs
}

/// Renders a single-line status label with the left-to-right brightness shimmer
/// when `phase` is `Some`, or steady muted text when `phase` is `None`.
pub(super) fn shimmer_text(text: impl Into<String>, p: Palette, phase: Option<f32>) -> AnyElement {
    let text = text.into();
    let highlights = shimmer_highlights(&text, p, phase);
    if highlights.is_empty() {
        text.into_any_element()
    } else {
        StyledText::new(text).with_highlights(highlights).into_any_element()
    }
}
