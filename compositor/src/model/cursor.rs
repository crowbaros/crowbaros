use crate::{
    model::{ids::SurfaceId, output::SCALE_ONE},
    xcursor::{CursorStyle, CursorTheme, DEFAULT_SHAPE},
};

/// What the pointer looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cursor {
    /// A client hid it.
    Hidden,
    /// A client's surface, with the hotspot in its own coordinates.
    Surface { surface: SurfaceId, hotspot: (i32, i32) },
    /// A shape a client named: `wp_cursor_shape_device_v1.shape`.
    Shape(u32),
}

pub(crate) struct Cursors {
    desktop: CursorTheme,
    trusted: CursorTheme,
    serial: u64,
}

impl Cursors {
    pub(crate) fn new() -> Self {
        let mut trusted = CursorTheme::bundled(CursorStyle::default());
        trusted.load_at_scale(DEFAULT_SHAPE, SCALE_ONE);
        Self {
            desktop: CursorTheme::none(),
            trusted,
            serial: 1,
        }
    }

    pub(crate) fn active(&self, protected: bool) -> &CursorTheme {
        if protected { &self.trusted } else { &self.desktop }
    }

    pub(crate) fn serial(&self, protected: bool) -> u64 {
        if protected { 0 } else { self.serial }
    }

    pub(crate) fn uses(&self, style: CursorStyle) -> bool {
        self.desktop.style() == Some(style)
    }

    pub(crate) fn load_shape(&mut self, shape: u32, scales: &[u32], protected: bool) {
        for &scale in scales {
            self.desktop.load_at_scale(shape, scale);
            if protected {
                self.trusted.load_at_scale(shape, scale);
            }
        }
    }

    pub(crate) fn load_scale(&mut self, scale: u32, scales: &[u32], cursor: Option<Cursor>) -> bool {
        self.trusted.load_scale(scale);
        let has_arrow = self.desktop.image(DEFAULT_SHAPE).is_some();
        self.desktop.load_scale(scale);
        if !has_arrow || self.desktop.image_at_scale(DEFAULT_SHAPE, scale).is_some() {
            return false;
        }
        self.replace(CursorTheme::system_fallback(), scales, cursor);
        self.desktop.load_scale(scale);
        true
    }

    pub(crate) fn retain_scales(&mut self, scales: &[u32]) {
        self.desktop.retain_scales(scales);
        self.trusted.retain_scales(scales);
    }

    pub(crate) fn replace(&mut self, mut theme: CursorTheme, scales: &[u32], cursor: Option<Cursor>) {
        if theme.style().is_none()
            && scales.iter().any(|&scale| {
                theme.load_at_scale(DEFAULT_SHAPE, scale);
                theme.image_at_scale(DEFAULT_SHAPE, scale).is_none()
            })
        {
            theme = CursorTheme::system_fallback();
        }
        for &scale in scales {
            theme.load_scale(scale);
            if let Some(Cursor::Shape(shape)) = cursor {
                theme.load_at_scale(shape, scale);
            }
        }
        self.desktop = theme;
        self.serial = self.serial.wrapping_add(1).max(1);
    }
}
