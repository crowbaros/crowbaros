use super::{CursorImage, scale_size};
use crate::{artwork::Treatment as Family, image::Image};
use fulcrum_wire::protocol::cursor_shape_v1::wp_cursor_shape_device_v1::shape;

const SIDE: usize = 144;
const AREA: u32 = (SIDE * SIDE) as u32;
const INKS: &[u8; 27] = include_bytes!("../../assets/cursors/inks.rgb");
type Mask = [u8; 2 + SIDE * SIDE * 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CursorStyle {
    family: Family,
    size: u32,
}

impl Default for CursorStyle {
    fn default() -> Self {
        Self {
            family: Family::Outline,
            size: 24,
        }
    }
}

impl CursorStyle {
    pub(crate) fn new(family: Family, size: i64) -> Option<Self> {
        matches!(size, 20 | 24 | 32 | 40 | 48).then_some(Self {
            family,
            size: size as u32,
        })
    }

    pub(super) fn image(self, shape: u32, scale_120: u32) -> CursorImage {
        let mask = mask(shape);
        let inks = &INKS.as_chunks::<9>().0[self.family.index()];
        let side = (scale_size(self.size, scale_120) as usize).min(SIDE);
        let mut image = Image::new(side as i32, side as i32);
        let layers = mask[2..].as_chunks::<3>().0;
        let spans: Vec<_> = (0..side).map(|at| coverage(at, side)).collect();
        for (y, rows) in spans.iter().enumerate() {
            for (x, columns) in spans.iter().enumerate() {
                let (mut edge, mut body, mut facet) = (0, 0, 0);
                for &(sy, height) in rows {
                    for &(sx, width) in columns {
                        let [a, b, c] = layers[sy * SIDE + sx];
                        let area = width * height;
                        edge += u32::from(a) * area;
                        body += u32::from(b) * area;
                        facet += u32::from(c) * area;
                    }
                }
                let channel = |i: usize| {
                    let sum =
                        edge * u32::from(inks[i]) + body * u32::from(inks[3 + i]) + facet * u32::from(inks[6 + i]);
                    ((sum + AREA * 255 / 2) / (AREA * 255)) as u8
                };
                let alpha = ((edge + body + facet + AREA / 2) / AREA) as u8;
                image.pixels[y * side + x] = u32::from_be_bytes([alpha, channel(0), channel(1), channel(2)]);
            }
        }
        let point = |at: u8| ((usize::from(at) * side + 12) / 24).min(side - 1) as i32;
        CursorImage {
            image,
            hotspot: (point(mask[0]), point(mask[1])),
        }
    }
}

fn coverage(at: usize, side: usize) -> Vec<(usize, u32)> {
    let start = at * SIDE;
    let end = start + SIDE;
    (start / side..end.div_ceil(side))
        .map(|index| {
            let left = start.max(index * side);
            let right = end.min((index + 1) * side);
            (index, (right - left) as u32)
        })
        .collect()
}

fn mask(kind: u32) -> &'static Mask {
    macro_rules! cursor {
        ($name:literal) => {
            include_bytes!(concat!("../../assets/cursors/", $name, ".mask"))
        };
    }
    match kind {
        shape::CONTEXT_MENU => cursor!("context-menu"),
        shape::HELP | shape::DND_ASK => cursor!("help"),
        shape::POINTER => cursor!("pointer"),
        shape::PROGRESS => cursor!("progress"),
        shape::WAIT => cursor!("wait"),
        shape::CELL => cursor!("cell"),
        shape::CROSSHAIR => cursor!("crosshair"),
        shape::TEXT => cursor!("text"),
        shape::VERTICAL_TEXT => cursor!("vertical-text"),
        shape::ALIAS => cursor!("alias"),
        shape::COPY => cursor!("copy"),
        shape::MOVE | shape::ALL_SCROLL | shape::ALL_RESIZE => cursor!("move"),
        shape::NO_DROP => cursor!("no-drop"),
        shape::NOT_ALLOWED => cursor!("not-allowed"),
        shape::GRAB => cursor!("grab"),
        shape::GRABBING => cursor!("grabbing"),
        shape::E_RESIZE => cursor!("east"),
        shape::N_RESIZE => cursor!("north"),
        shape::NE_RESIZE => cursor!("north-east"),
        shape::NW_RESIZE => cursor!("north-west"),
        shape::S_RESIZE => cursor!("south"),
        shape::SE_RESIZE => cursor!("south-east"),
        shape::SW_RESIZE => cursor!("south-west"),
        shape::W_RESIZE => cursor!("west"),
        shape::EW_RESIZE => cursor!("horizontal"),
        shape::NS_RESIZE => cursor!("vertical"),
        shape::NESW_RESIZE => cursor!("diagonal-up"),
        shape::NWSE_RESIZE => cursor!("diagonal-down"),
        shape::COL_RESIZE => cursor!("column"),
        shape::ROW_RESIZE => cursor!("row"),
        shape::ZOOM_IN => cursor!("zoom-in"),
        shape::ZOOM_OUT => cursor!("zoom-out"),
        _ => cursor!("arrow"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_crosshair_keeps_all_four_arms_and_center_visible_on_light_dark_and_accent_fills() {
        use crate::image::{contrast, over};
        for family in [Family::Outline, Family::Solid, Family::Duotone] {
            let style = CursorStyle::new(family, 20).unwrap();
            for scale in (120..=360).step_by(30) {
                let CursorImage { image, hotspot } = style.image(shape::CROSSHAIR, scale);
                let side = image.width;
                let third = side / 3;
                let center = (side + 1) / 2;
                assert_eq!(hotspot, (center, center));
                for bg in [0xff08_0d12, 0xffff_ffff, 0xffff_632b, 0xff1d_61e9, 0xff08_6a78] {
                    let visible = |x, y| contrast(over(image.pixel(x, y).unwrap(), bg), bg) >= 3.;
                    let inset = side * 5 / 12;
                    let dot = inset..side - inset;
                    assert!(
                        dot.clone().any(|y| dot.clone().any(|x| visible(x, y))),
                        "{family:?} {scale} {bg:#x} center"
                    );
                    for edge in [0..third, side - third..side] {
                        let middle = third..side - third;
                        let vertical = edge.clone().filter(|&y| middle.clone().any(|x| visible(x, y))).count();
                        let horizontal = edge.clone().filter(|&x| middle.clone().any(|y| visible(x, y))).count();
                        assert!(vertical >= 2 && horizontal >= 2, "{family:?} {scale} {bg:#x} {edge:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_bundled_shapes_remain_visible_and_premultiplied_at_every_supported_scale() {
        for kind in shape::DEFAULT..=shape::ALL_RESIZE {
            if kind != shape::DEFAULT {
                assert!(mask(kind) != mask(shape::DEFAULT), "shape {kind}");
            }
            for family in [Family::Outline, Family::Solid, Family::Duotone] {
                for size in [20, 24, 32, 40, 48] {
                    let style = CursorStyle::new(family, size).unwrap();
                    for scale in (120..=360).step_by(30) {
                        let CursorImage { image, hotspot: (x, y) } = style.image(kind, scale);
                        let side = ((size * i64::from(scale) + 60) / 120) as i32;
                        assert_eq!((image.width, image.height), (side, side));
                        assert!((0..side).contains(&x) && (0..side).contains(&y));
                        assert!(image.pixels.iter().any(|p| p >> 24 == 255));
                        assert!(image.pixels.contains(&0));
                        assert!(image.pixels.iter().all(|p| {
                            let [a, r, g, b] = p.to_be_bytes();
                            r.max(g).max(b) <= a
                        }));
                    }
                }
            }
        }
        assert!(mask(u32::MAX) == mask(shape::DEFAULT));
    }
}
