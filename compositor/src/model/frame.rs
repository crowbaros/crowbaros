use crate::{
    geometry::Rect,
    model::{modes::Mode, scene::FRAME_WIDTH},
};
use fulcrum_wire::protocol::{
    cursor_shape_v1::wp_cursor_shape_device_v1::shape, xdg_shell::xdg_toplevel::resize_edge as edge,
};

pub(crate) const HEIGHT: i32 = 30;
const BUTTON: i32 = 20;
const PADDING: i32 = 10;
const GAP: i32 = 8;
pub(crate) const MIN_TILE_WIDTH: i32 = 32 + 4 * BUTTON + 3 * GAP + PADDING;
const GRAB: i32 = FRAME_WIDTH + 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Move,
    Resize(u32),
    Minimize,
    Maximize,
    Restore,
    Tile,
    Close,
}

pub(crate) fn outer(content: Rect, height: i32) -> Rect {
    Rect::new(
        content.x,
        content.y.saturating_sub(height),
        content.width,
        content.height.saturating_add(height),
    )
}

pub(crate) fn reserve(mut bounds: Rect, height: i32) -> Rect {
    bounds.y += height;
    bounds.height = (bounds.height - height).max(1);
    bounds
}

pub(crate) fn buttons(bar: Rect, mode: Mode) -> impl Iterator<Item = (Part, Rect)> {
    let third = if mode == Mode::Floating {
        Part::Tile
    } else {
        Part::Restore
    };
    [Part::Close, third, Part::Maximize, Part::Minimize]
        .into_iter()
        .enumerate()
        .filter_map(move |(index, part)| {
            let offset = bar.width - PADDING - BUTTON - index as i32 * (BUTTON + GAP);
            (offset >= 0).then(|| {
                (
                    part,
                    Rect::new(bar.x + offset, bar.y + (HEIGHT - BUTTON) / 2, BUTTON, BUTTON),
                )
            })
        })
}

pub(crate) fn hit(content: Rect, height: i32, mode: Mode, (x, y): (i32, i32)) -> Option<Part> {
    if mode == Mode::Fullscreen {
        return None;
    }
    let rect = outer(content, height);
    if rect.contains(x, y) {
        if y >= content.y {
            return None;
        }
        return Some(
            buttons(rect, mode)
                .find(|(_, r)| r.contains(x, y))
                .map_or(Part::Move, |(part, _)| part),
        );
    }
    let right = rect.x.saturating_add(rect.width);
    let bottom = rect.y.saturating_add(rect.height);
    if x < rect.x.saturating_sub(GRAB)
        || x >= right.saturating_add(GRAB)
        || y < rect.y.saturating_sub(GRAB)
        || y >= bottom.saturating_add(GRAB)
    {
        return None;
    }
    let horizontal = if x < rect.x {
        edge::LEFT
    } else if x >= right {
        edge::RIGHT
    } else {
        0
    };
    let vertical = if y < rect.y {
        edge::TOP
    } else if y >= bottom {
        edge::BOTTOM
    } else {
        0
    };
    match mode {
        Mode::Floating => Some(Part::Resize(horizontal | vertical)),
        Mode::Left if horizontal == edge::RIGHT && vertical == 0 => Some(Part::Resize(horizontal)),
        Mode::Right if horizontal == edge::LEFT && vertical == 0 => Some(Part::Resize(horizontal)),
        _ => None,
    }
}

pub(crate) fn cursor(edges: u32) -> u32 {
    match edges {
        edge::TOP | edge::BOTTOM => shape::NS_RESIZE,
        edge::LEFT | edge::RIGHT => shape::EW_RESIZE,
        edge::TOP_LEFT | edge::BOTTOM_RIGHT => shape::NWSE_RESIZE,
        edge::BOTTOM_LEFT | edge::TOP_RIGHT => shape::NESW_RESIZE,
        _ => shape::DEFAULT,
    }
}

pub(crate) fn icon(app_id: &str) -> crate::image::Image {
    let mask = match app_id {
        "com.crowbaros.StudioSettings" | "com.crowbaros.LeverSettings" => include_bytes!("../../assets/settings.alpha"),
        "com.crowbaros.Files" => include_bytes!("../../assets/files.alpha"),
        "com.crowbaros.Editor" => include_bytes!("../../assets/pencil.alpha"),
        "com.crowbaros.Monitor" => include_bytes!("../../assets/display.alpha"),
        "com.crowbaros.Calc" | "com.crowbaros.Software" => include_bytes!("../../assets/apps.alpha"),
        "com.crowbaros.ThemeStudio" => include_bytes!("../../assets/palette.alpha"),
        "com.crowbaros.Viewer" | "mpv" => include_bytes!("../../assets/image.alpha"),
        "com.crowbaros.Agent" => include_bytes!("../../assets/robot.alpha"),
        "foot" | "footclient" | "foot-server" => include_bytes!("../../assets/terminal.alpha"),
        "chromium" | "chromium-browser" => include_bytes!("../../assets/browser.alpha"),
        _ => include_bytes!("../../assets/application.alpha"),
    };
    crate::image::Image {
        width: 16,
        height: 16,
        pixels: mask.iter().map(|a| u32::from(*a) * 0x0101_0101).collect(),
    }
}

pub(crate) fn decode_icon(text: &str) -> Option<crate::image::Image> {
    if text.len() != 2048 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut icon = crate::image::Image::new(16, 16);
    for (i, pixel) in icon.pixels.iter_mut().enumerate() {
        let rgba = u32::from_str_radix(&text[8 * i..8 * i + 8], 16).ok()?;
        let a = rgba & 255;
        let channel = |shift: u32| (((rgba >> shift) & 255) * a + 127) / 255;
        *pixel = a << 24 | channel(24) << 16 | channel(16) << 8 | channel(8);
    }
    Some(icon)
}
