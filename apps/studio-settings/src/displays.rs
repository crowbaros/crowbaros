// SPDX-License-Identifier: MIT
#[cfg(test)]
use crate::fulcrum::{FulcrumControl, SocketFulcrumControl};
#[cfg(test)]
use crowbar_actions::displays::OutputInfo;
use crowbar_actions::displays::{DisplayMode, OutputDraft};
#[cfg(test)]
use std::path::Path;

/// Fractional scales Fulcrum accepts, in 120ths (100% through 300% in 5% steps).
pub(crate) const SCALES: [i32; 41] = [
    120, 126, 132, 138, 144, 150, 156, 162, 168, 174, 180, 186, 192, 198, 204, 210, 216, 222, 228, 234, 240, 246, 252,
    258, 264, 270, 276, 282, 288, 294, 300, 306, 312, 318, 324, 330, 336, 342, 348, 354, 360,
];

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

pub(crate) fn format_scale(scale_120: i32) -> String {
    let pct = ((i64::from(scale_120) * 100) + 60) / 120;
    format!("{pct}%")
}

pub(crate) fn format_refresh(mhz: i32) -> String {
    if mhz <= 0 {
        return "Default".into();
    }
    format!("{} Hz", f64::from(mhz) / 1000.0)
}

pub(crate) fn logical_size(width: i32, height: i32, scale_120: i32) -> (i32, i32) {
    let scale = i64::from(if scale_120 > 0 { scale_120 } else { 120 });
    let logical = |pixels: i32| ((i64::from(pixels) * 120 + scale / 2) / scale).max(1) as i32;
    (logical(width), logical(height))
}

pub(crate) fn dedup_sorted_modes(modes: &[DisplayMode], current: DisplayMode) -> Vec<DisplayMode> {
    let mut list: Vec<DisplayMode> = Vec::with_capacity(modes.len() + 1);
    for &mode in modes {
        if mode.width > 0 && mode.height > 0 && !list.contains(&mode) {
            list.push(mode);
        }
    }
    if current.width > 0 && current.height > 0 && !list.contains(&current) {
        list.push(current);
    }
    list.sort_by(|a, b| {
        let area_a = i64::from(a.width) * i64::from(a.height);
        let area_b = i64::from(b.width) * i64::from(b.height);
        area_b
            .cmp(&area_a)
            .then_with(|| b.width.cmp(&a.width))
            .then_with(|| b.refresh.cmp(&a.refresh))
    });
    list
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
    fn scale_and_refresh_formatting_is_human_readable() {
        assert_eq!(SCALES.len(), 41);
        assert_eq!(SCALES[0], 120);
        assert_eq!(SCALES[40], 360);
        assert!(SCALES.windows(2).all(|pair| pair[1] - pair[0] == 6));
        assert_eq!(format_scale(120), "100%");
        assert_eq!(format_scale(126), "105%");
        assert_eq!(format_scale(132), "110%");
        assert_eq!(format_scale(150), "125%");
        assert_eq!(format_scale(156), "130%");
        assert_eq!(format_scale(162), "135%");
        assert_eq!(format_scale(180), "150%");
        assert_eq!(format_scale(240), "200%");
        assert_eq!(format_scale(360), "300%");

        assert_eq!(format_refresh(60000), "60 Hz");
        assert_eq!(format_refresh(120000), "120 Hz");
        assert_eq!(format_refresh(59950), "59.95 Hz");
        assert_eq!(format_refresh(59951), "59.951 Hz");
        assert_eq!(format_refresh(59900), "59.9 Hz");
        assert_eq!(format_refresh(0), "Default");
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
    fn dedup_sorted_modes_orders_by_area_then_refresh_and_keeps_current() {
        let modes = vec![
            DisplayMode {
                width: 1280,
                height: 720,
                refresh: 60000,
            },
            DisplayMode {
                width: 1920,
                height: 1080,
                refresh: 60000,
            },
            DisplayMode {
                width: 1920,
                height: 1080,
                refresh: 120000,
            },
            DisplayMode {
                width: 1920,
                height: 1080,
                refresh: 60000,
            },
        ];
        let current = DisplayMode {
            width: 1600,
            height: 900,
            refresh: 60000,
        };
        let sorted = dedup_sorted_modes(&modes, current);
        assert_eq!(
            sorted,
            vec![
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh: 120000,
                },
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh: 60000,
                },
                DisplayMode {
                    width: 1600,
                    height: 900,
                    refresh: 60000,
                },
                DisplayMode {
                    width: 1280,
                    height: 720,
                    refresh: 60000,
                },
            ]
        );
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
