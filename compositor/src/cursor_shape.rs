//! `wp_cursor_shape_manager_v1`: a client names the shape of its cursor,
//! as "text" or "pointer", and the compositor draws the system theme's
//! image of it, so a client need not carry cursor images of its own.
//!
//! As with `wl_pointer.set_cursor`, the client with pointer focus or the
//! active drag sets the shape. The compositor's own image comes back when
//! control changes hands (see `cursor.rs`). The table offers it to
//! every client.

use std::borrow::Cow;

use fulcrum_wire::protocol::cursor_shape_v1::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{cursor::Cursor, ids::ClientId},
};

/// The `wp_cursor_shape_manager_v1` version Fulcrum offers.
pub(crate) const CURSOR_SHAPE_VERSION: u32 = 2;

/// The last shape of each version: version 2 added `dnd_ask` and
/// `all_resize`.
fn last_shape(version: u32) -> u32 {
    if version >= 2 {
        wp_cursor_shape_device_v1::shape::ALL_RESIZE
    } else {
        wp_cursor_shape_device_v1::shape::ZOOM_OUT
    }
}

impl State {
    pub(crate) fn cursor_shape_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: wp_cursor_shape_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            wp_cursor_shape_manager_v1::Request::Destroy => Ok(()),
            wp_cursor_shape_manager_v1::Request::GetPointer {
                cursor_shape_device, ..
            } => {
                let client = self.dispatching_client(client_id);
                client.create(
                    cursor_shape_device,
                    Cow::Borrowed(wp_cursor_shape_device_v1::NAME),
                    Some(&wp_cursor_shape_device_v1::INFO),
                    version,
                    ObjectKind::CursorShapeDevice,
                )
            }
            // No client is offered tablets, so none holds a tool to name.
            wp_cursor_shape_manager_v1::Request::GetTabletToolV2 { .. } => Err(ProtocolError {
                object,
                code: fulcrum_wire::protocol::wayland::wl_display::error::INVALID_OBJECT,
                message: "no client has a tablet tool".into(),
            }),
        }
    }

    pub(crate) fn cursor_shape_device_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: wp_cursor_shape_device_v1::Request,
    ) -> Result<(), ProtocolError> {
        let wp_cursor_shape_device_v1::Request::SetShape { shape, .. } = request else {
            return Ok(());
        };
        if shape == 0 || shape > last_shape(version) {
            return Err(ProtocolError {
                object,
                code: wp_cursor_shape_device_v1::error::INVALID_SHAPE,
                message: format!("{shape} is not a shape of version {version}"),
            });
        }
        if self.cursor_client() != Some(client_id) {
            return Ok(());
        }
        self.load_cursor_shape(shape);
        self.set_client_cursor(Some(Cursor::Shape(shape)));
        self.queue_redraw_all();
        Ok(())
    }
}

impl State {
    /// Draws cursors with a theme: `name`, looked for on `path`, at `size`.
    /// With none, every shape is the compositor's own pointer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn use_cursor_theme(&mut self, path: Vec<std::path::PathBuf>, name: &str, size: u32) {
        self.set_cursor_theme(crate::xcursor::CursorTheme::new(path, name, size));
    }

    /// Draws cursors with the theme the environment names: `XCURSOR_THEME`,
    /// `XCURSOR_SIZE`, and `XCURSOR_PATH`.
    pub fn use_cursor_theme_from_environment(&mut self) {
        self.set_cursor_theme(crate::xcursor::CursorTheme::from_environment());
    }

    pub(crate) fn set_cursor_style(&mut self, style: crate::xcursor::CursorStyle) {
        if self.cursor_theme.desktop.style() != Some(style) {
            self.set_cursor_theme(crate::xcursor::CursorTheme::bundled(style));
        }
    }

    fn output_scales(&self) -> Vec<u32> {
        let mut scales: Vec<u32> = self.outputs().iter().map(|output| output.scale_120).collect();
        scales.push(crate::model::output::SCALE_ONE);
        scales.sort_unstable();
        scales.dedup();
        scales
    }

    /// Loads cached cursor shapes and the fallback square for `scale_120`.
    pub(crate) fn load_cursors_for_scale(&mut self, scale_120: u32) {
        let desktop = &mut self.cursor_theme.desktop;
        let has_arrow = desktop.image(crate::xcursor::DEFAULT_SHAPE).is_some();
        desktop.load_scale(scale_120);
        if has_arrow
            && desktop
                .image_at_scale(crate::xcursor::DEFAULT_SHAPE, scale_120)
                .is_none()
        {
            self.set_cursor_style(crate::xcursor::CursorStyle::default());
            self.cursor_theme.desktop.load_scale(scale_120);
        }
        self.cursor_theme.trusted.load_scale(scale_120);
    }

    fn load_cursor_shape(&mut self, shape: u32) {
        for scale in self.output_scales() {
            self.cursor_theme.desktop.load_at_scale(shape, scale);
            if self.cursor_protected() {
                self.cursor_theme.trusted.load_at_scale(shape, scale);
            }
        }
    }

    fn set_cursor_theme(&mut self, mut theme: crate::xcursor::CursorTheme) {
        let active_shape = match self.client_cursor() {
            Some(Cursor::Shape(shape)) => Some(shape),
            _ => None,
        };
        let scales = self.output_scales();
        if theme.style().is_none()
            && scales.iter().any(|&scale| {
                theme.load_at_scale(crate::xcursor::DEFAULT_SHAPE, scale);
                theme.image_at_scale(crate::xcursor::DEFAULT_SHAPE, scale).is_none()
            })
        {
            theme = crate::xcursor::CursorTheme::bundled(crate::xcursor::CursorStyle::default());
        }
        for scale in scales {
            theme.load_scale(scale);
            if let Some(shape) = active_shape {
                theme.load_at_scale(shape, scale);
            }
        }
        self.cursor_theme.replace(theme);
        if !self.cursor_protected() {
            self.queue_redraw_all();
        }
    }
}
