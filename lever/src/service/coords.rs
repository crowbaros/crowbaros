//! Capture pixel-to-logical coordinate mapping and Fulcrum window ID validation.

/// Dimensions of the last capture given to a thread for a window, used to map
/// capture pixel coordinates into Fulcrum's window-local logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CaptureCoords {
    pub(super) capture_width: u32,
    pub(super) capture_height: u32,
    pub(super) logical_width: u32,
    pub(super) logical_height: u32,
}

impl CaptureCoords {
    pub(super) fn from_capture(cap: &crate::fulcrum::CapturePayload) -> Self {
        Self {
            capture_width: cap.width.max(1),
            capture_height: cap.height.max(1),
            logical_width: cap.logical_width.unwrap_or(cap.width).max(1),
            logical_height: cap.logical_height.unwrap_or(cap.height).max(1),
        }
    }
}

/// Returns whether `window_id` is a valid hexadecimal Fulcrum window ID (`0x...`).
pub(super) fn is_valid_window_id(window_id: &str) -> bool {
    window_id
        .strip_prefix("0x")
        .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Maps a point `(px, py)` in capture pixel coordinates into window-local
/// logical coordinates using the window's last capture dimensions.
/// Refuses uncached windows or out-of-bounds coordinates instead of silently
/// clamping clicks onto a window's corner.
pub(super) fn map_capture_point(
    window_id: &str,
    px: i32,
    py: i32,
    coords: Option<CaptureCoords>,
) -> Result<(i32, i32), String> {
    if !is_valid_window_id(window_id) {
        return Err(format!(
            "{window_id:?} is not a window ID (window IDs look like \"0x5\" from desktop_context). Input tools only target open app windows, not displays or bare desktop space; call desktop_context to find a window ID and capture(id=\"0x...\") first."
        ));
    }
    let Some(c) = coords else {
        return Err(format!(
            "No capture is cached for window {window_id}; call capture(id={window_id:?}) first so coordinates match its scale."
        ));
    };
    if px < 0 || py < 0 || i64::from(px) >= i64::from(c.capture_width) || i64::from(py) >= i64::from(c.capture_height) {
        return Err(format!(
            "Coordinates ({px}, {py}) are outside the last capture bounds {}x{} for window {window_id}.",
            c.capture_width, c.capture_height
        ));
    }
    let lx = (((i64::from(px) * 2 + 1) * i64::from(c.logical_width)) / (2 * i64::from(c.capture_width)))
        .clamp(0, i64::from(c.logical_width) - 1) as i32;
    let ly = (((i64::from(py) * 2 + 1) * i64::from(c.logical_height)) / (2 * i64::from(c.capture_height)))
        .clamp(0, i64::from(c.logical_height) - 1) as i32;
    Ok((lx, ly))
}

/// Maps a rectangle `(px, py, pw, ph)` in capture pixel coordinates into
/// window-local logical `(x, y, w, h)` for `zoom`.
pub(super) fn map_capture_rect(
    window_id: &str,
    px: i32,
    py: i32,
    pw: i32,
    ph: i32,
    coords: Option<CaptureCoords>,
) -> Result<(i32, i32, i32, i32), String> {
    if !is_valid_window_id(window_id) {
        return Err(format!(
            "{window_id:?} is not a window ID (window IDs look like \"0x5\" from desktop_context). Zoom targets an open app window; call desktop_context to find a window ID and capture(id=\"0x...\") first."
        ));
    }
    let Some(c) = coords else {
        return Err(format!(
            "No capture is cached for window {window_id}; call capture(id={window_id:?}) first so zoom coordinates match its scale."
        ));
    };
    let cw = i64::from(c.capture_width);
    let ch = i64::from(c.capture_height);
    if px < 0
        || py < 0
        || pw <= 0
        || ph <= 0
        || i64::from(px) + i64::from(pw) > cw
        || i64::from(py) + i64::from(ph) > ch
    {
        return Err(format!(
            "Zoom rectangle ({px}, {py}, {pw}x{ph}) is outside the last capture bounds {}x{} for window {window_id}.",
            c.capture_width, c.capture_height
        ));
    }
    let lw = i64::from(c.logical_width);
    let lh = i64::from(c.logical_height);
    let x0 = ((i64::from(px) * lw) / cw).clamp(0, lw - 1);
    let y0 = ((i64::from(py) * lh) / ch).clamp(0, lh - 1);
    let x1 = ((i64::from(px) + i64::from(pw)) * lw + cw - 1) / cw;
    let y1 = ((i64::from(py) + i64::from(ph)) * lh + ch - 1) / ch;
    let x1 = x1.clamp(x0 + 1, lw);
    let y1 = y1.clamp(y0 + 1, lh);
    Ok((x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32))
}

#[cfg(test)]
mod tests {
    use super::{CaptureCoords, map_capture_point, map_capture_rect};

    #[test]
    fn maps_capture_pixel_coordinates_and_zoom_rects_across_scales() {
        let disp_pt_err = map_capture_point("HDMI-A-2", 900, 400, None).unwrap_err();
        assert!(disp_pt_err.contains("not a window ID"), "{disp_pt_err}");
        let disp_rect_err = map_capture_rect("HDMI-A-2", 0, 0, 100, 100, None).unwrap_err();
        assert!(disp_rect_err.contains("not a window ID"), "{disp_rect_err}");
        assert!(map_capture_point("0x1", 120, 80, None).is_err());
        assert!(map_capture_rect("0x1", 10, 20, 100, 50, None).is_err());

        let hidpi = Some(CaptureCoords {
            capture_width: 1200,
            capture_height: 900,
            logical_width: 800,
            logical_height: 600,
        });
        assert_eq!(map_capture_point("0x1", 600, 450, hidpi).unwrap(), (400, 300));
        assert!(map_capture_point("0x1", -1, 10, hidpi).is_err());
        assert!(map_capture_point("0x1", 1200, 10, hidpi).is_err());
        assert!(map_capture_point("0x1", 10, 900, hidpi).is_err());
        assert_eq!(
            map_capture_rect("0x1", 300, 150, 300, 300, hidpi).unwrap(),
            (200, 100, 200, 200)
        );
        assert!(map_capture_rect("0x1", 1100, 100, 200, 100, hidpi).is_err());
        assert!(map_capture_rect("0x1", -5, 10, 100, 100, hidpi).is_err());

        let downscaled = Some(CaptureCoords {
            capture_width: 1920,
            capture_height: 1080,
            logical_width: 3840,
            logical_height: 2160,
        });
        assert_eq!(map_capture_point("0x1", 960, 540, downscaled).unwrap(), (1921, 1081));
        assert_eq!(
            map_capture_rect("0x1", 100, 50, 200, 100, downscaled).unwrap(),
            (200, 100, 400, 200)
        );
    }
}
