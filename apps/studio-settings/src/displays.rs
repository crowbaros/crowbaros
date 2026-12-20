// SPDX-License-Identifier: MIT
#[cfg(test)]
use crate::fulcrum::{FulcrumControl, SocketFulcrumControl};
use crowbar_actions::displays::{DisplayMode, OutputDraft, OutputInfo};
use std::cmp::Reverse;
#[cfg(test)]
use std::path::Path;

pub(crate) const MIN_SCALE: i32 = 120;
pub(crate) const MAX_SCALE: i32 = 360;
pub(crate) const SCALE_STEP: i32 = 6;
pub(crate) const SCALE_PRESETS: [i32; 4] = [MIN_SCALE, 150, 180, 240];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelativeSide {
    Left,
    Right,
    Above,
    Below,
}

impl RelativeSide {
    pub(crate) const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Above, Self::Below];

    pub(crate) fn position(self, drafts: &[OutputDraft], selected: usize) -> Option<(i32, i32)> {
        let anchor = drafts.get(usize::from(selected == 0))?;
        let screen = drafts.get(selected)?;
        let (aw, ah) = logical_size(anchor.width, anchor.height, anchor.scale);
        let (w, h) = logical_size(screen.width, screen.height, screen.scale);
        let (x, y) = (anchor.x, anchor.y);
        Some(match self {
            Self::Left => (x.checked_sub(w)?, y),
            Self::Right => (x.checked_add(aw)?, y),
            Self::Above => (x, y.checked_sub(h)?),
            Self::Below => (x, y.checked_add(ah)?),
        })
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Above => "Above",
            Self::Below => "Below",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DiagramRect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DisplayError {
    Unavailable(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PartialApply {
    pub(crate) applied: Vec<String>,
    pub(crate) error: DisplayError,
}

impl DisplayError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Unavailable(msg) | Self::Failed(msg) => msg,
        }
    }
}

pub(crate) fn scale_percent(scale_120: i32) -> i64 {
    (i64::from(scale_120) * 100 + 60) / 120
}

pub(crate) fn format_scale(scale_120: i32) -> String {
    format!("{}%", scale_percent(scale_120))
}

pub(crate) fn monitor_name(output: &OutputInfo) -> &str {
    let identity = output.identity.trim();
    let identity = identity
        .strip_suffix(output.name.as_str())
        .and_then(|s| s.strip_suffix(' '))
        .map_or(identity, str::trim_end);
    if identity.is_empty() || identity == output.name {
        return &output.name;
    }
    if let Some((title, _)) = identity.rsplit_once(' ')
        && let Some((maker, model)) = title.split_once(' ')
        && maker.len() == 3
        && maker.bytes().all(|ch| ch.is_ascii_uppercase())
        && !model.trim().is_empty()
    {
        let model = model.trim();
        if model.len() == 4 && model.bytes().all(|ch| ch.is_ascii_hexdigit()) {
            return title.trim_end();
        }
        return model;
    }
    identity
}

pub(crate) fn same_resolution(a: DisplayMode, b: DisplayMode) -> bool {
    a.width == b.width && a.height == b.height
}

pub(crate) fn format_refresh(mode: DisplayMode, modes: &[DisplayMode]) -> String {
    if mode.refresh <= 0 {
        return "Default".into();
    }
    let hz = |mhz: i32| (i64::from(mhz) + 500) / 1000;
    if modes.iter().any(|&other| {
        same_resolution(mode, other) && other != mode && other.refresh > 0 && hz(other.refresh) == hz(mode.refresh)
    }) {
        format!("{} Hz", f64::from(mode.refresh) / 1000.)
    } else {
        format!("{} Hz", hz(mode.refresh))
    }
}

pub(crate) fn logical_size(width: i32, height: i32, scale_120: i32) -> (i32, i32) {
    let scale = i64::from(if scale_120 > 0 { scale_120 } else { 120 });
    let logical = |pixels: i32| ((i64::from(pixels) * 120 + scale / 2) / scale).max(1) as i32;
    (logical(width), logical(height))
}

pub(crate) struct ModeChoices {
    pub(crate) resolutions: Vec<DisplayMode>,
    pub(crate) refresh_rates: Vec<DisplayMode>,
}

impl ModeChoices {
    pub(crate) fn new(output: &OutputInfo) -> Self {
        let current = OutputDraft::from_output(output).mode();
        let mut modes: Vec<_> = output
            .modes
            .iter()
            .copied()
            .chain([current])
            .filter(|m| m.width > 0 && m.height > 0 && m.refresh >= 0)
            .collect();
        modes.sort_unstable_by_key(|m| Reverse((i64::from(m.width) * i64::from(m.height), m.width, m.refresh)));
        modes.dedup();
        let refresh_rates = modes.iter().copied().filter(|&m| same_resolution(m, current)).collect();
        modes.dedup_by_key(|m| (m.width, m.height));
        Self {
            resolutions: modes,
            refresh_rates,
        }
    }

    pub(crate) fn resolution_label(&self, mode: DisplayMode) -> String {
        let (width, height) = (mode.width, mode.height);
        let label = format!("{width}×{height}");
        if width <= 0
            || height <= 0
            || self
                .resolutions
                .iter()
                .all(|other| i64::from(width) * i64::from(other.height) == i64::from(height) * i64::from(other.width))
        {
            return label;
        }
        let (mut a, mut b) = (width, height);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let ratio = match (width / a, height / a) {
            (8, 5) => (16, 10),
            (5, 8) => (10, 16),
            (64, 27) | (43, 18) => (21, 9),
            (27, 64) | (18, 43) => (9, 21),
            other => other,
        };
        if ratio.0.max(ratio.1) > 32 || ratio.0.min(ratio.1) > 16 {
            label
        } else {
            format!("{label} · {}:{}", ratio.0, ratio.1)
        }
    }
}

fn origin(drafts: &[OutputDraft]) -> (i32, i32) {
    drafts
        .iter()
        .fold((i32::MAX, i32::MAX), |(x, y), d| (x.min(d.x), y.min(d.y)))
}

pub(crate) fn arrange_relative(drafts: &mut [OutputDraft], selected: usize, side: RelativeSide) {
    let Some(position) = side.position(drafts, selected) else {
        return;
    };
    let before = (drafts[selected].x, drafts[selected].y);
    if position == before {
        return;
    }
    let (left, top) = origin(drafts);
    (drafts[selected].x, drafts[selected].y) = position;
    let (x, y) = origin(drafts);
    if (x, y) == (left, top) {
        return;
    }
    let shifted = |d: &OutputDraft| {
        Some((
            left.checked_add_unsigned(d.x.abs_diff(x))?,
            top.checked_add_unsigned(d.y.abs_diff(y))?,
        ))
    };
    let Some(positions) = drafts.iter().map(shifted).collect::<Option<Vec<_>>>() else {
        (drafts[selected].x, drafts[selected].y) = before;
        return;
    };
    for (draft, position) in drafts.iter_mut().zip(positions) {
        (draft.x, draft.y) = position;
    }
}

/// Projects logical display rectangles into a centered preview canvas.
pub(crate) fn project_diagram(drafts: &[OutputDraft], canvas_w: f32, canvas_h: f32, pad: f32) -> Vec<DiagramRect> {
    if drafts.is_empty() {
        return Vec::new();
    }
    let boxes: Vec<(f32, f32, f32, f32)> = drafts
        .iter()
        .map(|d| {
            let (lw, lh) = logical_size(d.width, d.height, d.scale);
            (d.x as f32, d.y as f32, lw as f32, lh as f32)
        })
        .collect();
    let min_x = boxes.iter().map(|b| b.0).fold(f32::INFINITY, f32::min);
    let min_y = boxes.iter().map(|b| b.1).fold(f32::INFINITY, f32::min);
    let max_x = boxes.iter().map(|b| b.0 + b.2).fold(f32::NEG_INFINITY, f32::max);
    let max_y = boxes.iter().map(|b| b.1 + b.3).fold(f32::NEG_INFINITY, f32::max);
    let span_w = (max_x - min_x).max(1.0);
    let span_h = (max_y - min_y).max(1.0);
    let avail_w = (canvas_w - 2.0 * pad).max(1.0);
    let avail_h = (canvas_h - 2.0 * pad).max(1.0);
    let factor = (avail_w / span_w).min(avail_h / span_h);
    let scaled_w = span_w * factor;
    let scaled_h = span_h * factor;
    let offset_x = (canvas_w - scaled_w) * 0.5;
    let offset_y = (canvas_h - scaled_h) * 0.5;

    boxes
        .into_iter()
        .map(|(x, y, w, h)| DiagramRect {
            x: offset_x + (x - min_x) * factor,
            y: offset_y + (y - min_y) * factor,
            width: w * factor,
            height: h * factor,
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn fetch_outputs_at(path: &Path) -> Result<Vec<OutputInfo>, DisplayError> {
    SocketFulcrumControl::at(path).fetch_outputs()
}

#[cfg(test)]
pub(crate) fn apply_changes_at(
    path: &Path,
    live: &[OutputInfo],
    drafts: &[OutputDraft],
) -> Result<Vec<String>, PartialApply> {
    SocketFulcrumControl::at(path).apply_outputs(live, drafts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_socket_path(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        PathBuf::from("/tmp").join(format!("cb-disp-{}-{label}-{id}.sock", std::process::id(),))
    }

    fn sample_output(name: &str, w: i32, h: i32, x: i32, y: i32, scale: i32) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            identity: format!("EDID-{name}"),
            width: w,
            height: h,
            refresh: 60000,
            x,
            y,
            scale,
            modes: vec![
                DisplayMode {
                    width: w,
                    height: h,
                    refresh: 60000,
                },
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh: 59951,
                },
            ],
        }
    }

    #[test]
    fn each_step_adds_five_percent_and_the_presets_land_on_a_step() {
        let steps = (MIN_SCALE..=MAX_SCALE).step_by(SCALE_STEP as usize);
        assert_eq!(steps.clone().count(), 41);
        for (scale, percent) in steps.clone().zip((100..=300).step_by(5)) {
            assert_eq!(format_scale(scale), format!("{percent}%"));
        }
        for preset in SCALE_PRESETS {
            assert!(steps.clone().any(|scale| scale == preset));
        }
    }

    fn mode(width: i32, height: i32, refresh: i32) -> DisplayMode {
        DisplayMode { width, height, refresh }
    }

    #[test]
    fn whole_hertz_unless_distinct_rates_at_the_same_resolution_would_read_the_same() {
        let active = |refresh| mode(1920, 1080, refresh);
        for (rate, label) in [
            (0, "Default"),
            (29_970, "30 Hz"),
            (59_951, "60 Hz"),
            (119_991, "120 Hz"),
        ] {
            let modes = [active(rate), active(rate), mode(1280, 720, rate + 1)];
            assert_eq!(format_refresh(active(rate), &modes), label);
        }
        let rates = [60_000, 59_940, 59_991, 119_991].map(active);
        assert_eq!(
            rates.map(|m| format_refresh(m, &rates)),
            ["60 Hz", "59.94 Hz", "59.991 Hz", "120 Hz"]
        );
        let rates: Vec<_> = (59_500..60_500).map(active).collect();
        let labels: std::collections::HashSet<_> = rates.iter().map(|&m| format_refresh(m, &rates)).collect();
        assert_eq!(labels.len(), rates.len());
    }

    #[test]
    fn monitor_names_use_the_edid_model_or_an_existing_name_and_fall_back_to_the_connector() {
        let mut output = sample_output("HDMI-A-2", 1920, 1080, 0, 0, 120);
        for (identity, name) in [
            ("CRB Studio 27 SN0042", "Studio 27"),
            ("CRB Studio 27 SN0042 HDMI-A-2", "Studio 27"),
            ("  DEL DELL U2723QE 0  ", "DELL U2723QE"),
            ("BOE 08d4 0", "BOE 08d4"),
            ("CRB 1234 777 HDMI-A-2", "CRB 1234"),
            ("Dell U2723QE", "Dell U2723QE"),
            ("Virtual Display", "Virtual Display"),
            ("HDMI-A-2", "HDMI-A-2"),
            ("  ", "HDMI-A-2"),
        ] {
            output.identity = identity.into();
            assert_eq!(monitor_name(&output), name);
        }
    }

    #[test]
    fn logical_size_uses_120ths_scale() {
        assert_eq!(logical_size(3840, 2160, 120), (3840, 2160));
        assert_eq!(logical_size(3840, 2160, 150), (3072, 1728));
        assert_eq!(logical_size(3840, 2160, 240), (1920, 1080));
        assert_eq!(logical_size(2560, 1440, 180), (1707, 960));
        assert_eq!(logical_size(1440, 2560, 180), (960, 1707));
        assert_eq!(logical_size(1365, 767, 240), (683, 384));
        assert_eq!(logical_size(640, 400, 330), (233, 145));
        assert_eq!(logical_size(1280, 720, 0), (1280, 720));
    }

    #[test]
    fn each_size_offers_its_fastest_exact_mode_and_only_the_active_size_lists_rates() {
        let mut output = sample_output("DP-1", 1920, 1080, 0, 0, 120);
        output.modes = vec![
            mode(0, 720, 60_000),
            mode(1280, 720, 60_000),
            mode(2560, 1440, 59_951),
            mode(1920, 1080, 59_940),
            mode(2560, 1440, 119_991),
            mode(1920, 1080, 59_940),
            mode(1920, 1080, 120_000),
        ];
        for _ in 0..output.modes.len() {
            output.modes.rotate_left(1);
            let choices = ModeChoices::new(&output);
            assert_eq!(
                choices.resolutions,
                [
                    mode(2560, 1440, 119_991),
                    mode(1920, 1080, 120_000),
                    mode(1280, 720, 60_000),
                ]
            );
            assert_eq!(
                choices.refresh_rates,
                [
                    mode(1920, 1080, 120_000),
                    mode(1920, 1080, 60_000),
                    mode(1920, 1080, 59_940),
                ]
            );
            assert_eq!(choices.resolution_label(choices.resolutions[0]), "2560×1440");
        }
        output.modes.push(mode(6144, 2560, 60_000));
        output.modes.push(mode(1366, 768, 60_000));
        let choices = ModeChoices::new(&output);
        assert_eq!(choices.resolution_label(choices.resolutions[0]), "6144×2560 · 12:5");
        assert_eq!(choices.resolution_label(choices.resolutions[1]), "2560×1440 · 16:9");
        assert_eq!(choices.resolution_label(mode(1366, 768, 60_000)), "1366×768");
        assert_eq!(choices.resolution_label(mode(1440, 900, 60_000)), "1440×900 · 16:10");
        assert_eq!(choices.resolution_label(mode(900, 1440, 60_000)), "900×1440 · 10:16");
        assert_eq!(choices.resolution_label(mode(3440, 1440, 60_000)), "3440×1440 · 21:9");
        assert_eq!(choices.resolution_label(mode(5120, 2160, 60_000)), "5120×2160 · 21:9");
        assert_eq!(choices.resolution_label(mode(1080, 2560, 60_000)), "1080×2560 · 9:21");
        assert_eq!(choices.resolution_label(mode(1360, 768, 60_000)), "1360×768");
    }

    #[test]
    fn a_current_size_missing_from_the_list_stays_selectable_and_is_the_only_source_of_its_rate() {
        let mut output = sample_output("DP-1", 1280, 720, 0, 0, 120);
        output.modes = vec![mode(1600, 900, 59_991)];
        let choices = ModeChoices::new(&output);
        assert_eq!(choices.resolutions, [mode(1600, 900, 59_991), mode(1280, 720, 60_000)]);
        assert_eq!(choices.refresh_rates, [mode(1280, 720, 60_000)]);
    }

    #[test]
    fn arrange_relative_normalizes_negative_origins() {
        let out0 = sample_output("DP-1", 1920, 1080, 0, 0, 120);
        let out1 = sample_output("HDMI-A-1", 2560, 1440, 1920, 0, 240);
        let mut drafts = vec![OutputDraft::from_output(&out0), OutputDraft::from_output(&out1)];

        arrange_relative(&mut drafts, 1, RelativeSide::Left);
        assert_eq!((drafts[1].x, drafts[1].y), (0, 0));
        assert_eq!((drafts[0].x, drafts[0].y), (1280, 0));

        arrange_relative(&mut drafts, 1, RelativeSide::Above);
        assert_eq!((drafts[1].x, drafts[1].y), (0, 0));
        assert_eq!((drafts[0].x, drafts[0].y), (0, 720));

        arrange_relative(&mut drafts, 1, RelativeSide::Right);
        assert_eq!((drafts[0].x, drafts[0].y), (0, 0));
        assert_eq!((drafts[1].x, drafts[1].y), (1920, 0));
    }

    #[test]
    fn keeping_a_relative_position_preserves_the_origin_on_both_axes() {
        for (x, y, side) in [
            (680, 480, RelativeSide::Left),
            (1320, 480, RelativeSide::Right),
            (1000, 240, RelativeSide::Above),
            (1000, 720, RelativeSide::Below),
        ] {
            let first = sample_output("DP-1", 640, 480, 1000, 480, 240);
            let other = sample_output("DP-2", 320, 240, x, y, 120);
            let mut drafts = [OutputDraft::from_output(&first), OutputDraft::from_output(&other)];
            let before = drafts.clone();
            arrange_relative(&mut drafts, 1, side);
            assert_eq!(drafts, before);
        }
    }

    #[test]
    fn changing_position_and_back_returns_to_the_same_offset_desktop() {
        for (x, y) in [(1920, 80), (-1920, -80)] {
            let first = sample_output("DP-1", 2560, 1440, x, y, 180);
            let second = sample_output("DP-2", 1920, 1080, x + 1707, y, 120);
            let mut drafts = [OutputDraft::from_output(&first), OutputDraft::from_output(&second)];
            let original = drafts.clone();
            arrange_relative(&mut drafts, 1, RelativeSide::Below);
            assert_eq!((drafts[1].x, drafts[1].y), (x, y + 960));
            assert_eq!(drafts[0], original[0]);
            for side in [RelativeSide::Above, RelativeSide::Left, RelativeSide::Right] {
                arrange_relative(&mut drafts, 1, side);
                assert_eq!(origin(&drafts), (x, y));
                assert_eq!(side.position(&drafts, 1), Some((drafts[1].x, drafts[1].y)));
            }
            assert_eq!(drafts, original);
        }
    }

    #[test]
    fn moving_a_screen_cannot_shift_another_past_the_coordinate_limit() {
        let mut drafts = [
            sample_output("DP-1", 1920, 1080, 0, 0, 120),
            sample_output("DP-2", 1920, 1080, 1920, 0, 120),
            sample_output("DP-3", 640, 480, i32::MAX - 640, 0, 120),
        ]
        .map(|o| OutputDraft::from_output(&o));
        let original = drafts.clone();
        arrange_relative(&mut drafts, 1, RelativeSide::Left);
        assert_eq!(drafts, original);
    }

    #[test]
    fn a_small_diagram_keeps_each_screen_in_proportion_inside_the_stage() {
        let drafts = [
            sample_output("DP-1", 3840, 2160, 0, 0, 120),
            sample_output("HDMI-A-1", 1920, 1080, 3840, 0, 240),
            sample_output("DP-2", 800, 600, 4800, 0, 240),
        ]
        .map(|o| OutputDraft::from_output(&o));
        for (width, height) in [(165., 56.), (260., 96.), (900., 120.)] {
            let rects = project_diagram(&drafts, width, height, 4.);
            assert_eq!(rects.len(), drafts.len());
            for rect in &rects {
                assert!(rect.x >= 3.99 && rect.y >= 3.99);
                assert!(
                    rect.x + rect.width <= width - 3.99 && rect.y + rect.height <= height - 3.99,
                    "{rect:?} in {width} by {height}"
                );
            }
            assert!(
                rects
                    .windows(2)
                    .all(|pair| (pair[0].x + pair[0].width - pair[1].x).abs() < 0.01)
            );
        }
    }

    #[test]
    fn project_diagram_fits_and_centers_displays() {
        let out0 = sample_output("DP-1", 1920, 1080, 0, 0, 120);
        let out1 = sample_output("HDMI-A-1", 1920, 1080, 1920, 0, 120);
        let drafts = vec![OutputDraft::from_output(&out0), OutputDraft::from_output(&out1)];
        let rects = project_diagram(&drafts, 560.0, 148.0, 16.0);
        assert_eq!(rects.len(), 2);
        assert!(rects[0].x >= 15.9 && rects[0].y >= 15.9);
        assert!(rects[1].x + rects[1].width <= 560.0 - 15.9);
        assert!(rects[1].y + rects[1].height <= 148.0 - 15.9);
        assert!(rects[1].x > rects[0].x);
    }

    #[test]
    fn socket_roundtrip_fetches_and_applies_outputs() {
        let path = temp_socket_path("roundtrip");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in [
                r#"{"reply":"outputs","outputs":[{"name":"Virtual-1","identity":"QEMU Monitor","width":1280,"height":720,"refresh":60000,"x":0,"y":0,"scale":120,"modes":[{"width":1280,"height":720,"refresh":60000},{"width":1920,"height":1080,"refresh":60000}]}]}"#,
                r#"{"reply":"ok"}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                seen.push(serde_json::from_str::<serde_json::Value>(line.trim_end()).unwrap());
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
            seen
        });

        let outputs = fetch_outputs_at(&path).unwrap();
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].name, "Virtual-1");
        assert_eq!(outputs[0].scale, 120);
        assert_eq!(outputs[0].modes.len(), 2);

        let mut drafts = vec![OutputDraft::from_output(&outputs[0])];
        drafts[0].scale = 150;
        let applied = apply_changes_at(&path, &outputs, &drafts).unwrap();
        assert_eq!(applied, vec!["Virtual-1".to_string()]);

        let seen = server.join().unwrap();
        assert_eq!(seen[0], serde_json::json!({ "op": "outputs" }));
        assert_eq!(
            seen[1],
            serde_json::json!({
                "op": "configure_output",
                "name": "Virtual-1",
                "scale": 150
            })
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_socket_reports_unavailable_not_failure() {
        let missing = temp_socket_path("missing");
        let _ = std::fs::remove_file(&missing);
        let err = fetch_outputs_at(&missing).unwrap_err();
        assert!(matches!(err, DisplayError::Unavailable(_)));
    }
}
