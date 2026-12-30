//! What an output shows, back to front: the background, then each surface
//! in the order it is drawn, where it is drawn, at the size it is shown.
//!
//! The CPU renderer and the GLES renderer both draw a scene, so they agree on
//! what is on screen and in what order. The order is the shell's lower
//! layers, the windows bottom to top with their popups, the shell's upper
//! layers, and the popups of layers.

use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_shell_v1;

pub use crate::model::scene::{FRAME_AGENT, FRAME_AGENT_ON_LIGHT, FRAME_FOCUSED, FRAME_UNFOCUSED, FRAME_WIDTH};
use crate::{
    State,
    geometry::{Rect, TreePlacement, subtract_rect},
    identity::CaptureOwner,
    image::Image,
    model::{
        cursor::Cursor,
        ids::SurfaceId,
        layer::{LayerSurface, Viewer, kept_from},
        modes::Mode,
        scene::{AGENT_RING, Audience, Element, FrameStyle, FrameTheme, Glyph, OutputView, Scene, agent_pointer, fit},
        windows::Window,
    },
    surface::MAX_SUBSURFACE_DEPTH,
    windows::intersects,
    xcursor::{POINTER_COLOUR, POINTER_SIZE},
};

/// The width of the brief accent outline drawn around a captured window or
/// display on every take, in logical pixels.
pub(crate) const CAPTURE_OUTLINE_WIDTH: i32 = 4;
/// Inner highlight width drawn inside [`CAPTURE_OUTLINE_WIDTH`] so a capture
/// outline is unmistakable even on a window that already holds focus.
pub(crate) const CAPTURE_OUTLINE_INNER_WIDTH: i32 = 2;
/// High-contrast inner highlight colour for the capture outline ring.
pub const CAPTURE_OUTLINE_INNER: u32 = 0xfff5_fafc;
/// Outer accent width of the standing outline drawn inside a window while the
/// Agent's pointer is at work in it, in logical pixels.
pub(crate) const USE_OUTLINE_OUTER_WIDTH: i32 = 2;
/// Contrast seam width between the outer and inner rings of the standing use
/// outline, in logical pixels.
pub(crate) const USE_OUTLINE_GAP_WIDTH: i32 = 1;
/// Inner accent width of the standing use outline, in logical pixels.
pub(crate) const USE_OUTLINE_INNER_WIDTH: i32 = 2;

/// How much of what an output shows a scene of it holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// All of it.
    Live,
    /// The desktop, whether or not idle art covers it.
    Desktop,
    /// The desktop as a recording holds it: less the asks, and the layers
    /// kept from [`Viewer::Recording`].
    Recording,
    /// All of it, as an app may picture it: less the layers kept from
    /// [`Viewer::App`].
    App,
}

impl View {
    fn audience(self) -> Audience {
        match self {
            Self::Live | Self::Desktop | Self::Recording => Audience::Person,
            Self::App => Audience::App,
        }
    }
}

impl State {
    pub(crate) fn ask_tone(&self) -> crate::model::ask_act::AskTone {
        use crate::model::ask_act::AskTone;
        let canvas = self.theme_colors.background();
        let [_, red, green, blue] = canvas.to_be_bytes();
        if crate::image::light_canvas(canvas) {
            AskTone::Light
        } else if red == green && green == blue {
            AskTone::Neutral
        } else {
            AskTone::Dark
        }
    }

    pub(crate) fn frame_palette(&self) -> crate::model::frame::Palette {
        crate::model::frame::Palette::from_canvas(self.theme_colors.background())
    }

    pub(crate) fn set_theme_colors(&mut self, colors: [u32; 3]) {
        self.set_frames(FrameTheme::plain(colors));
        self.set_cursor_style(crate::xcursor::CursorStyle::default());
    }

    pub(crate) fn frame_icon(&self, app_id: &str) -> crate::model::icons::Icon {
        crate::model::icons::Icon::for_app(app_id, self.frame_palette().ink, self.theme_colors.icons())
    }

    pub(crate) fn set_frames(&mut self, theme: FrameTheme) {
        if self.theme_colors != theme {
            let previous = (self.frame_palette().ink, self.theme_colors.icons());
            self.theme_colors = theme;
            let ink = self.frame_palette().ink;
            if previous != (ink, theme.icons()) {
                let serial = self.next_icon_serial();
                for window in &mut self.windows {
                    if window.icon.refresh(ink, theme.icons()) {
                        window.icon_serial = serial;
                    }
                }
            }
            if !self.locked() {
                self.queue_redraw_all();
            }
        }
    }

    pub(crate) fn set_frame_icon(&mut self, surface: SurfaceId, icon: crate::model::icons::Icon) {
        let serial = self.next_icon_serial();
        if let Some(window) = self.window_mut(surface)
            && window.icon != icon
        {
            window.icon = icon;
            window.icon_serial = serial;
            self.queue_redraw_for(surface);
            self.queue_redraw_for_frame(surface);
        }
    }

    /// What an output shows now.
    ///
    /// From the bottom: the background and bottom layers, the windows with
    /// their frames and popups, the top layers, and the overlay layers with
    /// the layers' popups. A fullscreen window covers the top layers, the
    /// bar and the dock, and nothing else the shell draws: it and every
    /// window above it go between the top layers and the overlay.
    pub(crate) fn scene(&self, number: u64) -> Option<Scene> {
        let scene = self.logical_scene(number, View::Live)?;
        Some(self.in_pixels(number, scene))
    }

    pub(crate) fn scene_without_idle_art(&self, number: u64) -> Option<Scene> {
        let scene = self.logical_scene(number, View::Desktop)?;
        Some(self.in_pixels(number, scene))
    }

    /// The same, in the output's logical units: what the scene is before it
    /// is scaled to the output's pixels.
    fn logical_scene(&self, number: u64, view: View) -> Option<Scene> {
        let output = self.outputs().iter().find(|output| output.number == number)?;
        let origin = output.position;
        let to_output = |(x, y): (i32, i32)| (x - origin.0, y - origin.1);
        let mut elements = Vec::new();
        // When locked, render only the lock screen (or blank if none, see `lock.rs`).
        if self.locked() {
            for layer in self.layers.iter().filter(|layer| {
                layer.output == number && layer.mapped && self.is_lock_screen(layer.surface) && !self.lock_screen_held()
            }) {
                self.push_placed_tree(
                    layer.surface,
                    self.layer_placement(layer, to_output((layer.rect.x, layer.rect.y))),
                    &mut elements,
                    0,
                );
            }
            return Some(Scene {
                output: Some(OutputView::Live(number)),
                size: output.logical_size(),
                background: crate::lock::LOCKED_BACKGROUND,
                elements,
            });
        }
        if matches!(view, View::Live | View::App) && self.showing_idle_art() {
            if let Some(surface) = self.idle_view(number) {
                self.push_tree(surface, (0, 0), &mut elements, 0);
            }
            return Some(Scene {
                output: Some(OutputView::Live(number)),
                size: output.logical_size(),
                background: crate::lock::LOCKED_BACKGROUND,
                elements,
            });
        }
        let kept_out = |layer: &LayerSurface| match view {
            View::Live | View::Desktop => false,
            View::Recording => kept_from(Viewer::Recording, &layer.namespace),
            View::App => kept_from(Viewer::App, &layer.namespace),
        };
        let layers = |kinds: &[u32], elements: &mut Vec<Element>| {
            for kind in kinds {
                let stacked = self.stacked_layers(*kind);
                for layer in stacked
                    .into_iter()
                    .filter(|layer| layer.output == number && !kept_out(layer))
                {
                    self.push_placed_tree(
                        layer.surface,
                        self.layer_placement(layer, to_output((layer.rect.x, layer.rect.y))),
                        elements,
                        0,
                    );
                }
            }
        };
        let on_output = self.workspace_on_output(number);
        let showing: Vec<&Window> = self
            .window_stack()
            .iter()
            .filter(|window| window.workspace == on_output && !window.minimized)
            .collect();
        let split = showing
            .iter()
            .rposition(|window| window.mode == Mode::Fullscreen)
            .unwrap_or(showing.len());
        let output_logical = output.logical_size();
        let output_bounds = Rect::new(0, 0, output_logical.0, output_logical.1);
        let focused = self.keyboard_focus_surface().map(|focus| self.root_of(focus));
        let windows = |windows: &[&Window], elements: &mut Vec<Element>| {
            for window in windows {
                self.push_window(window, focused, origin, output_bounds, view.audience(), elements);
            }
        };
        layers(
            &[
                zwlr_layer_shell_v1::layer::BACKGROUND,
                zwlr_layer_shell_v1::layer::BOTTOM,
            ],
            &mut elements,
        );
        // Draw agent workspaces at their own size centered over the canvas with a border (`agent_workspaces.rs`).
        if crate::agent_workspaces::is_agent_workspace(on_output)
            && let Some(area) = self.agent_workspace_rect(on_output)
        {
            let (ax, ay) = to_output((area.x, area.y));
            let inner = Rect::new(ax, ay, area.width, area.height);
            push_surround(
                inner,
                output_bounds,
                self.theme_colors.background(),
                self.theme_colors.unfocused(),
                &mut elements,
            );
        }
        // Draw active agent pointers/drag icons above sibling windows per band, skipping covered ones and staying below overlays.
        let push_agent_pointers = |band: &[&Window], elements: &mut Vec<Element>| {
            for window in band {
                let Some(owner) = self.window_owner(window.surface) else {
                    continue;
                };
                if self.is_window_fully_covered(window.surface) {
                    continue;
                }
                let Some(thread_state) = self.agent_thread(owner) else {
                    continue;
                };
                if thread_state.pointer_window != Some(window.surface) {
                    continue;
                }
                let Some((lx, ly)) = thread_state.pointer_pos else {
                    continue;
                };
                let rect = self.window_rect(window);
                let (wx, wy) = to_output((rect.x, rect.y));
                let at = (wx.saturating_add(lx), wy.saturating_add(ly));
                if let Some(icon_surface) = self.agent_drag_icon(owner)
                    && let Some(icon) = self.surface(icon_surface)
                {
                    let (dx, dy) = icon.current.drag_offset;
                    let mut icon_elements = Vec::new();
                    self.push_tree(
                        icon_surface,
                        (at.0.saturating_add(dx), at.1.saturating_add(dy)),
                        &mut icon_elements,
                        0,
                    );
                    elements.extend(clip_cursor_surfaces(elements, output_bounds, icon_elements));
                }
                let rect = agent_pointer::placed(at, crate::model::output::SCALE_ONE);
                if rect.overlaps(&output_bounds) {
                    elements.push(Element::Glyph {
                        rect,
                        colour: self.theme_colors.focused(),
                        glyph: Glyph::AgentPointer,
                    });
                }
            }
        };
        windows(&showing[..split], &mut elements);
        push_agent_pointers(&showing[..split], &mut elements);
        layers(&[zwlr_layer_shell_v1::layer::TOP], &mut elements);
        windows(&showing[split..], &mut elements);
        push_agent_pointers(&showing[split..], &mut elements);
        layers(&[zwlr_layer_shell_v1::layer::OVERLAY], &mut elements);
        for popup in self.layer_popups(number) {
            if self
                .layer_of_popup(popup)
                .and_then(|layer| self.layer_of(layer))
                .is_some_and(kept_out)
            {
                continue;
            }
            if let Some(corner) = self.xdg_location(popup, 0) {
                let geometry = self.window_geometry(popup);
                self.push_tree(
                    popup,
                    to_output((corner.0 - geometry.x, corner.1 - geometry.y)),
                    &mut elements,
                    0,
                );
            }
        }
        // Draw capture outlines above OVERLAY layers and popups so drawers cannot hide active takes.
        let mut outline_targets: Vec<crate::model::shares::CaptureOutlineTarget> = self.capture_outline_targets();
        for target in self.open_capture_stream_targets() {
            if !outline_targets.contains(&target) {
                outline_targets.push(target);
            }
        }
        for target in &outline_targets {
            match target {
                crate::model::shares::CaptureOutlineTarget::Window(surface) => {
                    if let Some(window) = showing.iter().find(|w| w.surface == *surface) {
                        let rect = self.window_rect(window);
                        let (x, y) = to_output((rect.x, rect.y));
                        let local = Rect::new(x, y, rect.width, rect.height);
                        let expanded = if window.mode == Mode::Fullscreen {
                            local
                        } else {
                            Rect::new(
                                local.x.saturating_sub(FRAME_WIDTH),
                                local.y.saturating_sub(FRAME_WIDTH),
                                local.width.saturating_add(2 * FRAME_WIDTH),
                                local.height.saturating_add(2 * FRAME_WIDTH),
                            )
                        };
                        let clamped = expanded.intersection(&output_bounds);
                        if !clamped.is_empty() {
                            push_capture_outline(clamped, self.theme_colors.focused(), &mut elements);
                        }
                    }
                }
                crate::model::shares::CaptureOutlineTarget::Display(name) if name == &output.name => {
                    push_capture_outline(output_bounds, self.theme_colors.focused(), &mut elements);
                }
                crate::model::shares::CaptureOutlineTarget::Display(_) => {}
            }
        }
        // Draw trusted asks last above everything except the human cursor, and exclude them from captures.
        if view != View::Recording
            && let Some((scrim_rect, card)) = self.ask_scene_elements(number)
        {
            elements.push(Element::Scrim {
                rect: scrim_rect,
                colour: crate::ask::ASK_SCRIM,
            });
            if let Some((card_rect, serial)) = card {
                elements.push(Element::Ask {
                    rect: card_rect,
                    serial,
                });
            }
        }
        Some(Scene {
            output: Some(match view {
                View::Live | View::Desktop => OutputView::Live(number),
                View::Recording | View::App => OutputView::Capture(number),
            }),
            size: output_logical,
            background: self.theme_colors.background(),
            elements,
        })
    }

    /// Whether a thread's capture of a display leaves a layer out: the
    /// wallpaper (`BACKGROUND` layer, replaced by the theme's flat canvas
    /// colour), and those kept from [`Viewer::Thread`].
    fn is_capture_excluded_layer(&self, layer: &LayerSurface) -> bool {
        layer.layer() == zwlr_layer_shell_v1::layer::BACKGROUND || kept_from(Viewer::Thread, &layer.namespace)
    }

    /// Whether `surface` is on the active workspace and intersects at least one
    /// connected output, so Fulcrum can visibly outline any capture of it.
    pub(crate) fn is_window_visibly_on_screen(&self, surface: SurfaceId) -> bool {
        if !self.window_is_shown(surface) {
            return false;
        }
        let Some(window) = self.window_stack().iter().find(|w| w.surface == surface) else {
            return false;
        };
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return false;
        }
        self.outputs().iter().any(|output| {
            let (ow, oh) = output.logical_size();
            let output_bounds = Rect::new(output.position.0, output.position.1, ow, oh);
            !rect.intersection(&output_bounds).is_empty()
        })
    }

    /// Whether any surface element in `scene` is backed by a GPU dma-buf
    /// texture that the CPU fallback renderer cannot draw.
    pub(crate) fn scene_has_gpu_content(&self, scene: &Scene) -> bool {
        scene.elements.iter().any(|element| match element {
            Element::Surface { surface, .. } => self
                .surface(*surface)
                .is_some_and(|s| matches!(s.current.content, Some(crate::model::surface::Content::Gpu(_)))),
            Element::Solid { .. }
            | Element::Frame { .. }
            | Element::Cursor { .. }
            | Element::Icon { .. }
            | Element::Glyph { .. }
            | Element::Scrim { .. }
            | Element::Ask { .. } => false,
        })
    }

    /// Offscreen scene for capturing a display at its native pixel resolution,
    /// replacing the wallpaper (`BACKGROUND` layer) with the theme's flat
    /// canvas colour and excluding the Agent's surface (drawer or popped-out
    /// window), the floating mark overlay, any ask cards, active capture
    /// outlines, and the Agent's pointer.
    ///
    /// `recorded` is of a thread's recording, which leaves out what no
    /// recording holds too, so it never shows more than the thread's capture.
    pub(crate) fn display_capture_scene_native(
        &self,
        number: u64,
        paint_cursors: bool,
        recorded: bool,
    ) -> Option<Scene> {
        if self.locked() {
            return None;
        }
        let output = self.outputs().iter().find(|output| output.number == number)?;
        let origin = output.position;
        let to_output = |(x, y): (i32, i32)| (x - origin.0, y - origin.1);
        let left_out = |layer: &LayerSurface| {
            self.is_capture_excluded_layer(layer) || recorded && kept_from(Viewer::Recording, &layer.namespace)
        };
        let mut elements = Vec::new();
        let layers = |kinds: &[u32], elements: &mut Vec<Element>| {
            for kind in kinds {
                let stacked = self.stacked_layers(*kind);
                for layer in stacked
                    .into_iter()
                    .filter(|layer| layer.output == number && !left_out(layer))
                {
                    self.push_placed_tree(
                        layer.surface,
                        self.layer_placement(layer, to_output((layer.rect.x, layer.rect.y))),
                        elements,
                        0,
                    );
                }
            }
        };
        let showing: Vec<&Window> = self
            .window_stack()
            .iter()
            .filter(|window| {
                window.workspace == self.workspace_on_output(number)
                    && !window.minimized
                    && !self.is_agent_window(window.surface)
            })
            .collect();
        let split = showing
            .iter()
            .rposition(|window| window.mode == Mode::Fullscreen)
            .unwrap_or(showing.len());
        let output_logical = output.logical_size();
        let output_bounds = Rect::new(0, 0, output_logical.0, output_logical.1);
        let focused = self.keyboard_focus_surface().map(|focus| self.root_of(focus));
        let windows = |windows: &[&Window], elements: &mut Vec<Element>| {
            for window in windows {
                self.push_window(window, focused, origin, output_bounds, Audience::Thread, elements);
            }
        };
        // Omit BACKGROUND wallpaper layers so display captures show the flat canvas background.
        layers(&[zwlr_layer_shell_v1::layer::BOTTOM], &mut elements);
        windows(&showing[..split], &mut elements);
        layers(&[zwlr_layer_shell_v1::layer::TOP], &mut elements);
        windows(&showing[split..], &mut elements);
        layers(&[zwlr_layer_shell_v1::layer::OVERLAY], &mut elements);
        for popup in self.layer_popups(number) {
            if let Some(layer_surface) = self.layer_of_popup(popup)
                && self.layer_of(layer_surface).is_some_and(left_out)
            {
                continue;
            }
            if let Some(corner) = self.xdg_location(popup, 0) {
                let geometry = self.window_geometry(popup);
                self.push_tree(
                    popup,
                    to_output((corner.0 - geometry.x, corner.1 - geometry.y)),
                    &mut elements,
                    0,
                );
            }
        }
        let scene = Scene {
            output: Some(OutputView::Capture(number)),
            size: output.logical_size(),
            background: self.theme_colors.background(),
            elements,
        };
        let pixel_scene = if paint_cursors {
            self.with_output_cursor_in_pixels(number, scene)
        } else {
            self.in_pixels(number, scene)
        };
        (pixel_scene.size.0 > 0 && pixel_scene.size.1 > 0).then_some(pixel_scene)
    }

    pub(crate) fn workspace_preview_scene(&self, workspace: u32, width: i32) -> Option<Scene> {
        let area = self.agent_workspace(workspace)?;
        let bounds = Rect::new(0, 0, area.size.0, area.size.1);
        let mut elements = Vec::new();
        for window in self
            .window_stack()
            .iter()
            .filter(|w| w.workspace == workspace && !w.minimized)
        {
            let client = self.surface(window.surface)?.client;
            let start = elements.len();
            self.push_window(window, None, area.origin, bounds, Audience::Person, &mut elements);
            if elements[start..].iter().any(|element| match element {
                Element::Surface { surface, .. } => self.surface(*surface).is_none_or(|s| s.client != client),
                _ => false,
            }) {
                return None;
            }
        }
        Some(
            Scene {
                output: None,
                size: area.size,
                background: self.theme_colors.background(),
                elements,
            }
            .fitted((width, width)),
        )
    }

    /// The pixels of an output a recording of it, or of a region of it in its
    /// logical coordinates, holds. `None` where the region is wholly outside.
    pub(crate) fn recorded_area(&self, number: u64, region: Option<Rect>) -> Option<Rect> {
        let output = self.outputs().iter().find(|output| output.number == number)?;
        let whole = Rect::new(0, 0, output.size.0, output.size.1);
        let area = region.map_or(whole, |region| {
            let (width, height) = output.logical_size();
            let inside = region.intersection(&Rect::new(0, 0, width, height));
            scale_rect(inside, output.scale_120).intersection(&whole)
        });
        (!area.is_empty()).then_some(area)
    }

    /// What a recording of an output, or of a region of it, holds now: what
    /// the output shows, less the asks and the layers left out by name.
    pub(crate) fn recording_scene(&self, number: u64, region: Option<Rect>, paint_cursors: bool) -> Option<Scene> {
        if self.locked() {
            return None;
        }
        let area = self.recorded_area(number, region)?;
        let scene = self.logical_scene(number, View::Recording)?;
        let scene = if paint_cursors {
            self.with_output_cursor_in_pixels(number, scene)
        } else {
            self.in_pixels(number, scene)
        };
        Some(scene.cropped(area))
    }

    /// Whether a capture of a window is refused to its owner. The lock holds
    /// every window from a thread but its own, which only it reaches
    /// (`thread_can_see_window`), and every window from the recorder. The
    /// Agent's popped-out surface is the person's to record, never a thread's.
    fn window_capture_refused(&self, surface: SurfaceId, owner: CaptureOwner) -> bool {
        match owner {
            CaptureOwner::Thread(_) => {
                (self.locked() && self.window_thread(surface).is_none()) || self.is_agent_window(surface)
            }
            CaptureOwner::Recorder => self.locked(),
            CaptureOwner::ThreadRecording(_) => self.locked() || self.is_agent_window(surface),
        }
    }

    /// Whether the pointer is over a window or a popup of it, with nothing
    /// above it there.
    fn pointer_is_in(&self, window: SurfaceId) -> bool {
        let (x, y) = self.pointer_at();
        self.surface_under(x, y)
            .and_then(|(surface, _)| self.window_of_focus(surface))
            == Some(window)
    }

    /// Native pixel dimensions of a window `owner` may capture, bounded to
    /// [`MAX_CAPTURE_EDGE`] so an oversized geometry cannot exhaust memory.
    pub(crate) fn window_capture_pixel_size(&self, surface: SurfaceId, owner: CaptureOwner) -> Option<(i32, i32)> {
        if self.window_capture_refused(surface, owner) {
            return None;
        }
        let window = self.window_stack().iter().find(|w| w.surface == surface)?;
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let scale_120 = self
            .output_of_window(surface)
            .and_then(|number| self.outputs().iter().find(|o| o.number == number))
            .map_or(crate::model::output::SCALE_ONE, |o| o.scale_120);
        let pix_w = ((i64::from(rect.width) * i64::from(scale_120) + 60) / 120).max(1) as u64;
        let pix_h = ((i64::from(rect.height) * i64::from(scale_120) + 60) / 120).max(1) as u64;
        let (dst_w, dst_h) = scaled_dimensions_u64(pix_w, pix_h, MAX_CAPTURE_EDGE);
        Some((dst_w as i32, dst_h as i32))
    }

    /// Offscreen scene for capturing a single window (its surface tree and
    /// mapped popups) at its native pixel resolution. The person's pointer is
    /// in a recording only while it is in the window itself.
    pub(crate) fn window_capture_scene_native(
        &self,
        surface: SurfaceId,
        owner: CaptureOwner,
        paint_cursors: bool,
    ) -> Option<Scene> {
        if self.window_capture_refused(surface, owner) {
            return None;
        }
        let window = self.window_stack().iter().find(|w| w.surface == surface)?;
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let origin = (rect.x, rect.y);
        let src_w = i64::from(rect.width);
        let src_h = i64::from(rect.height);
        let to_window = |(x, y): (i32, i32)| (x.saturating_sub(origin.0), y.saturating_sub(origin.1));
        let mut elements = Vec::new();
        self.push_tree(window.surface, to_window(self.window_origin(window)), &mut elements, 0);
        for popup in &self.popups {
            if self.toplevel_of(*popup) != Some(window.surface) || !self.xdg[popup].mapped {
                continue;
            }
            if let Some(corner) = self.xdg_location_any_workspace(*popup, 0) {
                let geometry = self.window_geometry(*popup);
                self.push_tree(
                    *popup,
                    to_window((corner.0.saturating_sub(geometry.x), corner.1.saturating_sub(geometry.y))),
                    &mut elements,
                    0,
                );
            }
        }
        if paint_cursors
            && !self.locked()
            && self.window_is_shown(surface)
            && (!owner.is_recorders() || self.pointer_is_in(surface))
        {
            elements.extend(self.window_cursor_elements(rect));
        }
        let scale_120 = self
            .output_of_window(surface)
            .and_then(|number| self.outputs().iter().find(|o| o.number == number))
            .map_or(crate::model::output::SCALE_ONE, |o| o.scale_120);
        let pix_w = ((src_w * i64::from(scale_120) + 60) / 120).max(1) as u64;
        let pix_h = ((src_h * i64::from(scale_120) + 60) / 120).max(1) as u64;
        let (dst_w, dst_h) = scaled_dimensions_u64(pix_w, pix_h, MAX_CAPTURE_EDGE);
        let downscaled = u64::from(dst_w) != pix_w || u64::from(dst_h) != pix_h;
        let (map_src_w, map_src_h, map_dst_w, map_dst_h) = if downscaled {
            (src_w, src_h, i64::from(dst_w), i64::from(dst_h))
        } else {
            (120, 120, i64::from(scale_120), i64::from(scale_120))
        };
        let bounds = Rect::new(0, 0, dst_w as i32, dst_h as i32);
        for element in &mut elements {
            match element {
                Element::Surface { rect: r, .. }
                | Element::Solid { rect: r, .. }
                | Element::Frame { rect: r, .. }
                | Element::Cursor { rect: r, .. }
                | Element::Icon { rect: r, .. }
                | Element::Glyph { rect: r, .. }
                | Element::Scrim { rect: r, .. }
                | Element::Ask { rect: r, .. } => {
                    *r = rescale_rect_i64(*r, map_src_w, map_src_h, map_dst_w, map_dst_h);
                }
            }
        }
        elements.retain(|element| {
            let rect = match element {
                Element::Surface { rect, .. }
                | Element::Solid { rect, .. }
                | Element::Frame { rect, .. }
                | Element::Cursor { rect, .. }
                | Element::Icon { rect, .. }
                | Element::Glyph { rect, .. }
                | Element::Scrim { rect, .. }
                | Element::Ask { rect, .. } => rect,
            };
            rect.overlaps(&bounds)
        });
        Some(Scene {
            output: None,
            size: (dst_w as i32, dst_h as i32),
            background: self.theme_colors.background(),
            elements,
        })
    }

    /// A scene in an output's logical units, scaled to its pixels. Each
    /// edge is rounded on its own, so that what meets still meets.
    fn in_pixels(&self, number: u64, mut scene: Scene) -> Scene {
        let Some(output) = self.outputs().iter().find(|output| output.number == number) else {
            return scene;
        };
        scene.size = output.size;
        if output.scale_120 != crate::model::output::SCALE_ONE {
            for element in &mut scene.elements {
                if let Element::Glyph {
                    rect,
                    glyph: Glyph::AgentPointer,
                    ..
                } = element
                {
                    let (x, y) = agent_pointer::tip(*rect);
                    let tip = scale_rect(Rect::new(x, y, 0, 0), output.scale_120);
                    *rect = agent_pointer::placed((tip.x, tip.y), output.scale_120);
                    continue;
                }
                element.rescale(|rect| scale_rect(rect, output.scale_120));
            }
        }
        scene
    }

    /// A window, its frame and its popups, with what `audience` is told of
    /// the Agent: the ring and sign of a thread's window, and the standing
    /// outline of one a thread is using.
    fn push_window(
        &self,
        window: &Window,
        focused: Option<SurfaceId>,
        origin: (i32, i32),
        output_bounds: Rect,
        audience: Audience,
        elements: &mut Vec<Element>,
    ) {
        let to_output = |(x, y): (i32, i32)| (x - origin.0, y - origin.1);
        let has_keyboard =
            focused.is_some_and(|focus| focus == window.surface || self.toplevel_of(focus) == Some(window.surface));
        let colour = if has_keyboard {
            self.theme_colors.focused()
        } else {
            self.theme_colors.unfocused()
        };
        let tile = window.tile();
        let rect = tile.unwrap_or_else(|| self.window_rect(window));
        let (x, y) = to_output((rect.x, rect.y));
        let rect = Rect::new(x, y, rect.width, rect.height);
        let fullscreen = window.mode == Mode::Fullscreen;
        let palette = self.frame_palette();
        let agent =
            (audience == Audience::Person && self.is_threads_window(window.surface)).then(|| self.theme_colors.agent());
        let agent_owner = (audience != Audience::Thread)
            .then(|| self.window_owner(window.surface))
            .flatten();
        let first = elements.len();
        self.push_tree(window.surface, to_output(self.window_origin(window)), elements, 0);
        if tile.is_some() {
            for element in &mut elements[first..] {
                if let Element::Surface { clip, .. } = element {
                    *clip = Some(rect);
                }
            }
        }
        if !fullscreen {
            let height = self.bar_height(window.surface);
            let outer = crate::model::frame::outer(rect, height);
            if height == 0 {
                push_rings(elements, outer, FRAME_WIDTH, colour, agent);
            } else {
                let bar = Rect::new(outer.x, outer.y, outer.width, height);
                let mut style = self.theme_colors.style();
                if bar.width < crate::model::frame::MIN_TILE_WIDTH {
                    style.radius = 0;
                }
                if window.mode != Mode::Floating {
                    style.radius = 0;
                    style.shadow = 0;
                    if style.border < FRAME_WIDTH {
                        push_border(elements, outer, FRAME_WIDTH, palette.surface);
                    }
                }
                if style.radius > 0 || style.shadow > 0 {
                    if let Some(agent) = agent {
                        let own = style.border.min(FRAME_WIDTH - AGENT_RING);
                        let ring = FrameStyle {
                            border: own + AGENT_RING,
                            ..style
                        };
                        ring.decorate(outer, height, agent, palette.surface, elements);
                        style = FrameStyle {
                            border: own,
                            shadow: 0,
                            ..style
                        };
                    }
                    if agent.is_none() || style.border > 0 {
                        style.decorate(outer, height, colour, palette.surface, elements);
                    }
                } else {
                    push_rings(elements, outer, style.border, colour, agent);
                    elements.push(Element::Solid {
                        rect: bar,
                        colour: palette.surface,
                    });
                }
                if style.border == 0 && has_keyboard {
                    elements.push(Element::Solid {
                        rect: Rect::new(bar.x, bar.y + height - 2, bar.width, 2),
                        colour,
                    });
                }
                let (px, py) = self.pointer_at();
                let hover = if audience != Audience::Thread && bar.contains(px as i32 - origin.0, py as i32 - origin.1)
                {
                    self.frame_under_pointer()
                        .filter(|(id, _)| *id == window.surface)
                        .map(|(_, part)| part)
                } else {
                    None
                };
                push_titlebar(elements, window, bar, hover, palette, agent);
            }
        }
        for popup in &self.popups {
            if self.toplevel_of(*popup) != Some(window.surface) || !self.xdg[popup].mapped {
                continue;
            }
            if let Some(corner) = self.xdg_location_any_workspace(*popup, 0) {
                let geometry = self.window_geometry(*popup);
                self.push_tree(
                    *popup,
                    to_output((corner.0 - geometry.x, corner.1 - geometry.y)),
                    elements,
                    0,
                );
            }
        }
        if fullscreen {
            // Keep focus frame on fullscreen edges even during agent ownership so keyboard focus stays visible.
            match agent {
                Some(agent) => {
                    let inside = push_ring_inside(rect, AGENT_RING, agent, elements);
                    push_ring_inside(inside, FRAME_WIDTH - AGENT_RING, colour, elements);
                }
                None => {
                    push_ring_inside(rect, FRAME_WIDTH, colour, elements);
                }
            }
        }
        if agent_owner.is_some() {
            // Inset fullscreen agent outline by 2px so it sits cleanly inside the focus frame.
            let outline_bounds = if fullscreen {
                Rect::new(
                    rect.x.saturating_add(FRAME_WIDTH),
                    rect.y.saturating_add(FRAME_WIDTH),
                    rect.width.saturating_sub(2 * FRAME_WIDTH),
                    rect.height.saturating_sub(2 * FRAME_WIDTH),
                )
            } else {
                rect
            };
            let clamped = outline_bounds.intersection(&output_bounds);
            if !clamped.is_empty() {
                push_use_outline(
                    clamped,
                    self.theme_colors.focused(),
                    self.theme_colors.background(),
                    elements,
                );
            }
        }
    }

    /// A surface tree's elements, as for the cursor.
    pub(crate) fn push_tree_public(&self, id: SurfaceId, at: (i32, i32), elements: &mut Vec<Element>) {
        self.push_tree(id, at, elements, 0);
    }

    /// What an output shows, with the pointer's image above it, for a
    /// backend that draws the pointer.
    pub(crate) fn scene_with_cursor(&self, number: u64) -> Option<Scene> {
        let scene = self.logical_scene(number, View::Live)?;
        Some(self.with_output_cursor_in_pixels(number, scene))
    }

    pub(crate) fn mirror_scene(&self, number: u64) -> Option<Scene> {
        let mut scene = if self.locked() || self.showing_idle_art() {
            self.scene_with_cursor(number)?
        } else {
            self.recording_scene(number, None, true)?
        };
        scene.output = Some(OutputView::Mirror(number));
        Some(scene)
    }

    /// What a client's own picture of an output shows, with or without the
    /// pointer's image.
    pub(crate) fn screencopy_scene(&self, number: u64, cursor: bool, audience: Audience) -> Option<Scene> {
        let view = match audience {
            Audience::Person => View::Live,
            Audience::App | Audience::Thread => View::App,
        };
        let scene = self.logical_scene(number, view)?;
        Some(if cursor {
            self.with_output_cursor_in_pixels(number, scene)
        } else {
            self.in_pixels(number, scene)
        })
    }

    fn with_output_cursor_in_pixels(&self, number: u64, mut scene: Scene) -> Scene {
        let (logical_cursor, own_shape) = self.output_cursor_parts(number, &scene);
        scene.elements.extend(logical_cursor);
        let mut pixel_scene = self.in_pixels(number, scene);
        if let Some(shape) = own_shape
            && let Some(element) = self.own_pointer_in_pixels(number, shape)
        {
            pixel_scene.elements.push(element);
        }
        pixel_scene
    }

    /// An output's frame with the pointer, drawn by the CPU renderer.
    pub fn render_output_with_cursor(&self, number: u64) -> Option<Image> {
        let scene = self.scene_with_cursor(number)?;
        Some(self.draw_scene(&scene))
    }

    /// A surface and its subsurfaces, in their stacking order, with the
    /// surface's corner at `at`. A surface that shows nothing hides its
    /// subsurfaces too.
    fn push_tree(&self, id: SurfaceId, at: (i32, i32), elements: &mut Vec<Element>, depth: usize) {
        self.push_placed_tree(id, TreePlacement::new(at), elements, depth);
    }

    fn push_placed_tree(&self, id: SurfaceId, placement: TreePlacement, elements: &mut Vec<Element>, depth: usize) {
        let Some(surface) = self.surface(id) else {
            return;
        };
        if surface.current.content.is_none() {
            return;
        }
        for member in &surface.stack {
            if *member == id {
                elements.push(Element::Surface {
                    surface: id,
                    rect: placement.rect(surface.current.size()),
                    clip: None,
                });
            } else if depth < MAX_SUBSURFACE_DEPTH
                && let Some(child) = self.surface(*member)
            {
                self.push_placed_tree(*member, placement.child(child.position), elements, depth + 1);
            }
        }
    }

    /// Draws a scene with the CPU renderer.
    pub(crate) fn draw_scene(&self, scene: &Scene) -> Image {
        let mut image = Image::new(scene.size.0, scene.size.1);
        let mut frames = std::collections::HashMap::new();
        let mut glyphs = std::collections::HashMap::new();
        image.fill(Rect::new(0, 0, scene.size.0, scene.size.1), scene.background);
        for element in &scene.elements {
            match element {
                Element::Surface { surface, rect, clip } => {
                    if let Some(surface) = self.surface(*surface) {
                        surface.current.draw_into(&mut image, *rect, clip.unwrap_or(*rect));
                    }
                }
                Element::Solid { rect, colour } => image.fill(*rect, *colour),
                Element::Frame { rect, tile } => {
                    let size = tile.size(*rect);
                    let piece = frames.entry((*tile, size)).or_insert_with(|| tile.image(size));
                    image.draw_scaled(piece, *rect);
                }
                Element::Cursor { shape, scale_120, rect } => {
                    if let Some(cursor) = self.cursor_image_at_scale(*shape, *scale_120) {
                        image.draw_scaled(&cursor.image, *rect);
                    }
                }
                Element::Icon { rect, surface, .. } => {
                    if let Some(w) = self.window_stack().iter().find(|w| w.surface == *surface) {
                        image.draw_scaled(w.icon.image(), *rect);
                    }
                }
                Element::Glyph { rect, colour, glyph } => {
                    if rect.width > 0 && rect.height > 0 {
                        let piece = glyphs
                            .entry((rect.width, rect.height, *colour, *glyph))
                            .or_insert_with(|| {
                                crate::model::frame::glyph_image(*glyph, rect.width, rect.height, *colour)
                            });
                        image.draw(piece, (rect.x, rect.y));
                    }
                }
                Element::Scrim { rect, colour } => image.fill(*rect, *colour),
                Element::Ask { rect, .. } => {
                    if let Some((_, card)) = self.ask_rendered_image() {
                        image.draw_scaled(card, *rect);
                    }
                }
            }
        }
        image
    }

    /// The theme's image of a shape at the pointer, or the square where
    /// there is no theme.
    pub(crate) fn own_pointer(&self, at: (i32, i32), shape: u32) -> Element {
        match self.cursor_image(shape) {
            Some(cursor) => Element::Cursor {
                shape,
                scale_120: crate::model::output::SCALE_ONE,
                rect: Rect::new(
                    at.0.saturating_sub(cursor.hotspot.0),
                    at.1.saturating_sub(cursor.hotspot.1),
                    cursor.image.width,
                    cursor.image.height,
                ),
            },
            None => Element::Solid {
                rect: Rect::new(at.0, at.1, POINTER_SIZE, POINTER_SIZE),
                colour: POINTER_COLOUR,
            },
        }
    }

    fn own_pointer_in_pixels(&self, number: u64, shape: u32) -> Option<Element> {
        let output = self.outputs().iter().find(|o| o.number == number)?;
        let (x, y) = self.pointer_at();
        let px = (
            crate::cursor::scale_point(x, output.position.0, output.scale_120),
            crate::cursor::scale_point(y, output.position.1, output.scale_120),
        );
        Some(match self.cursor_image_at_scale(shape, output.scale_120) {
            Some(cursor) => Element::Cursor {
                shape,
                scale_120: output.scale_120,
                rect: Rect::new(
                    px.0.saturating_sub(cursor.hotspot.0),
                    px.1.saturating_sub(cursor.hotspot.1),
                    cursor.image.width,
                    cursor.image.height,
                ),
            },
            None => {
                let side = crate::xcursor::scale_size(POINTER_SIZE as u32, output.scale_120) as i32;
                Element::Solid {
                    rect: Rect::new(px.0, px.1, side, side),
                    colour: POINTER_COLOUR,
                }
            }
        })
    }

    fn output_cursor_parts(&self, output: u64, scene: &Scene) -> (Vec<Element>, Option<u32>) {
        if self.showing_idle_art() {
            return (Vec::new(), None);
        }
        let Some(position) = self.outputs().iter().find(|o| o.number == output).map(|o| o.position) else {
            return (Vec::new(), None);
        };
        let (x, y) = self.pointer_at();
        let at = (
            (x as i32).saturating_sub(position.0),
            (y as i32).saturating_sub(position.1),
        );
        let mut elements = Vec::new();
        if let Some(surface) = self.drag_icon()
            && let Some(icon) = self.surface(surface)
        {
            let (dx, dy) = icon.current.drag_offset;
            self.push_tree_public(
                surface,
                (at.0.saturating_add(dx), at.1.saturating_add(dy)),
                &mut elements,
            );
        }
        let own_shape = match self.output_cursor() {
            None => Some(self.own_cursor_shape()),
            Some(Cursor::Shape(shape)) => Some(shape),
            Some(Cursor::Hidden) => None,
            Some(Cursor::Surface { surface, hotspot }) => {
                self.push_tree_public(
                    surface,
                    (at.0.saturating_sub(hotspot.0), at.1.saturating_sub(hotspot.1)),
                    &mut elements,
                );
                None
            }
        };
        let bounds = Rect::new(0, 0, scene.size.0, scene.size.1);
        let elements = clip_cursor_surfaces(&scene.elements, bounds, elements);
        (elements, own_shape)
    }

    /// The person's pointer image in a window's logical coordinates, for
    /// `ext-image-copy-capture-v1` window captures with `PAINT_CURSORS`.
    /// Never includes the Agent's pointer.
    pub(crate) fn window_cursor_elements(&self, window_rect: Rect) -> Vec<Element> {
        let (x, y) = self.pointer_at();
        let at = (
            (x as i32).saturating_sub(window_rect.x),
            (y as i32).saturating_sub(window_rect.y),
        );
        let bounds = Rect::new(0, 0, window_rect.width, window_rect.height);
        let mut elements = Vec::new();
        if let Some(surface) = self.drag_icon()
            && let Some(icon) = self.surface(surface)
        {
            let (dx, dy) = icon.current.drag_offset;
            self.push_tree_public(
                surface,
                (at.0.saturating_add(dx), at.1.saturating_add(dy)),
                &mut elements,
            );
        }
        let own_shape = match self.client_cursor() {
            None => Some(self.own_cursor_shape()),
            Some(Cursor::Shape(shape)) => Some(shape),
            Some(Cursor::Hidden) => None,
            Some(Cursor::Surface { surface, hotspot }) => {
                self.push_tree_public(
                    surface,
                    (at.0.saturating_sub(hotspot.0), at.1.saturating_sub(hotspot.1)),
                    &mut elements,
                );
                None
            }
        };
        if let Some(shape) = own_shape {
            elements.push(self.own_pointer(at, shape));
        }
        elements.retain(|element| match element {
            Element::Surface { rect, .. }
            | Element::Solid { rect, .. }
            | Element::Frame { rect, .. }
            | Element::Cursor { rect, .. }
            | Element::Icon { rect, .. }
            | Element::Glyph { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Ask { rect, .. } => intersects(rect, &bounds),
        });
        elements
    }

    /// Draws everything an output shows with the CPU renderer: the
    /// background, the shell's lower layers, the windows bottom to top with
    /// their popups, and the shell's upper layers.
    #[cfg(any(test, feature = "test-support"))]
    pub fn render_output(&self, number: u64) -> Option<Image> {
        let scene = self.scene(number)?;
        Some(self.draw_scene(&scene))
    }

    /// Returns `true` when every visible on-screen pixel of `surface` is
    /// covered by mapped windows stacked above it on the active workspace.
    pub(crate) fn is_window_fully_covered(&self, surface: SurfaceId) -> bool {
        self.window_area_covered(surface, None)
    }

    pub(crate) fn window_area_covered(&self, surface: SurfaceId, area: Option<Rect>) -> bool {
        let showing: Vec<&crate::model::windows::Window> = self
            .windows
            .iter()
            .filter(|w| self.window_is_shown(w.surface))
            .collect();
        let Some(pos) = showing.iter().position(|w| w.surface == surface) else {
            return true;
        };
        let window = showing[pos];
        let mut rect = window.tile().unwrap_or_else(|| self.window_rect(window));
        if let Some(area) = area {
            let (x, y) = self.window_origin(window);
            rect = rect.intersection(&area.translated(x, y));
        }
        if rect.is_empty() {
            return true;
        }
        let mut remaining: Vec<Rect> = self
            .outputs()
            .iter()
            .filter(|o| self.workspace_on_output(o.number) == window.workspace)
            .filter_map(|o| {
                let clipped = rect.intersection(&o.rect());
                (!clipped.is_empty()).then_some(clipped)
            })
            .collect();
        if remaining.is_empty() {
            return true;
        }
        // Match `logical_scene` paint order: every window after `pos` in `showing` paints above `showing[pos]`.
        for cover in &showing[pos + 1..] {
            if cover.workspace != window.workspace
                || !self.surface(cover.surface).is_some_and(|s| s.current.content.is_some())
            {
                continue;
            }
            let cover_rect = if cover.mode == Mode::Fullscreen {
                self.window_rect(cover)
            } else {
                crate::model::frame::outer(
                    cover.tile().unwrap_or_else(|| self.window_rect(cover)),
                    self.bar_height(cover.surface),
                )
            };
            if cover_rect.is_empty() {
                continue;
            }
            let mut next = Vec::with_capacity(remaining.len());
            for piece in remaining {
                subtract_rect(piece, cover_rect, &mut next);
            }
            remaining = next;
            if remaining.is_empty() {
                return true;
            }
            if remaining.len() > 64 {
                // Keep rectangle subtraction bounded on pathological stacks.
                return false;
            }
        }
        remaining.is_empty()
    }
}

/// Pushes one solid ring of thickness `width` inside `bounds` and returns the
/// remaining inner rectangle.
fn push_ring_inside(bounds: Rect, width: i32, colour: u32, elements: &mut Vec<Element>) -> Rect {
    if bounds.width <= 0 || bounds.height <= 0 || width <= 0 {
        return Rect::default();
    }
    for side in frame_inside_width(bounds, width) {
        if !side.is_empty() {
            elements.push(Element::Solid { rect: side, colour });
        }
    }
    Rect::new(
        bounds.x + width,
        bounds.y + width,
        bounds.width - 2 * width,
        bounds.height - 2 * width,
    )
}

/// Pushes a standing double-rail Agent use outline (outer accent + 1px theme
/// canvas seam + inner accent) inside `bounds` so a window in use stays
/// visually unmistakable even when it also holds keyboard focus.
fn push_use_outline(bounds: Rect, accent: u32, seam: u32, elements: &mut Vec<Element>) {
    let gap_inset = push_ring_inside(bounds, USE_OUTLINE_OUTER_WIDTH, accent, elements);
    if gap_inset.width > 2 * USE_OUTLINE_GAP_WIDTH && gap_inset.height > 2 * USE_OUTLINE_GAP_WIDTH {
        let inner_inset = push_ring_inside(gap_inset, USE_OUTLINE_GAP_WIDTH, seam, elements);
        if inner_inset.width > 2 * USE_OUTLINE_INNER_WIDTH && inner_inset.height > 2 * USE_OUTLINE_INNER_WIDTH {
            let _ = push_ring_inside(inner_inset, USE_OUTLINE_INNER_WIDTH, accent, elements);
        }
    }
}

/// Pushes a two-ring capture outline (outer accent border + crisp inner light
/// ring) inside `bounds` so a take indicator is distinct from the normal focus
/// frame.
fn push_capture_outline(bounds: Rect, accent: u32, elements: &mut Vec<Element>) {
    let inset = push_ring_inside(bounds, CAPTURE_OUTLINE_WIDTH, accent, elements);
    if inset.width > 2 * CAPTURE_OUTLINE_INNER_WIDTH && inset.height > 2 * CAPTURE_OUTLINE_INNER_WIDTH {
        let _ = push_ring_inside(inset, CAPTURE_OUTLINE_INNER_WIDTH, CAPTURE_OUTLINE_INNER, elements);
    }
}

impl Scene {
    pub(crate) fn fitted(mut self, max_size: (i32, i32)) -> Self {
        let (w, h) = self.size;
        let area = fit(self.size, (w.min(max_size.0), h.min(max_size.1)));
        let size = (area.width, area.height);
        if area.is_empty() {
            self.elements.clear();
            self.size = size;
            return self;
        }
        if self.size == size {
            return self;
        }
        let bounds = Rect::new(0, 0, area.width, area.height);
        self.elements.retain_mut(|element| {
            element.rescale(|rect| {
                rescale_rect_i64(
                    rect,
                    i64::from(w),
                    i64::from(h),
                    i64::from(area.width),
                    i64::from(area.height),
                )
            });
            element.visible_rect().overlaps(&bounds)
        });
        self.size = size;
        self
    }
}

/// Defensive upper bound on a single capture buffer's longest edge in pixels.
const MAX_CAPTURE_EDGE: u64 = 8192;

/// Proportional dimensions bounded to `max_edge` on the longest edge using
/// overflow-safe `u64` arithmetic.
pub(crate) fn scaled_dimensions_u64(w: u64, h: u64, max_edge: u64) -> (u32, u32) {
    let longest = w.max(h);
    if longest <= max_edge {
        return (w.max(1) as u32, h.max(1) as u32);
    }
    let (nw, nh) = if w >= h {
        let nh = ((u128::from(h) * u128::from(max_edge) + u128::from(w) / 2) / u128::from(w)) as u64;
        (max_edge, nh.max(1))
    } else {
        let nw = ((u128::from(w) * u128::from(max_edge) + u128::from(h) / 2) / u128::from(h)) as u64;
        (nw.max(1), max_edge)
    };
    (nw.max(1) as u32, nh.max(1) as u32)
}

fn rescale_rect_i64(rect: Rect, src_w: i64, src_h: i64, dst_w: i64, dst_h: i64) -> Rect {
    let map = |v: i64, src: i64, dst: i64| -> i32 {
        let scaled = (i128::from(v) * i128::from(dst) + i128::from(src) / 2).div_euclid(i128::from(src));
        scaled.clamp(i128::from(i32::MIN / 2), i128::from(i32::MAX / 2)) as i32
    };
    let left = map(i64::from(rect.x), src_w, dst_w);
    let top = map(i64::from(rect.y), src_h, dst_h);
    let right = map(i64::from(rect.x) + i64::from(rect.width), src_w, dst_w);
    let bottom = map(i64::from(rect.y) + i64::from(rect.height), src_h, dst_h);
    Rect::new(left, top, right.saturating_sub(left), bottom.saturating_sub(top))
}

/// A rectangle in logical units, in the pixels of an output at a scale in
/// 120ths: each edge rounded to the nearest pixel.
pub(crate) fn scale_rect(rect: Rect, scale_120: u32) -> Rect {
    let scale = i64::from(scale_120);
    let pixel = |value: i64| (value * scale + 60).div_euclid(120) as i32;
    let (left, top) = (pixel(i64::from(rect.x)), pixel(i64::from(rect.y)));
    let right = pixel(i64::from(rect.x) + i64::from(rect.width));
    let bottom = pixel(i64::from(rect.y) + i64::from(rect.height));
    Rect::new(left, top, right - left, bottom - top)
}

fn clip_cursor_surfaces(scene: &[Element], bounds: Rect, elements: Vec<Element>) -> Vec<Element> {
    let mut clipped = Vec::new();
    for element in elements {
        let Element::Surface { surface, rect, .. } = element else {
            continue;
        };
        let inside = rect.intersection(&bounds);
        if !inside.is_empty() {
            clipped.extend(cursor_clips(scene, inside).into_iter().map(|clip| Element::Surface {
                surface,
                rect,
                clip: Some(clip),
            }));
        }
    }
    clipped
}

fn cursor_clips(scene: &[Element], bounds: Rect) -> Vec<Rect> {
    let mut pending = vec![bounds];
    let mut visible = Vec::new();
    let mut next = Vec::new();
    for element in scene.iter().rev() {
        let show = match element {
            Element::Surface { .. } => true,
            Element::Solid { .. } | Element::Frame { .. } | Element::Ask { .. } => false,
            _ => continue,
        };
        let cover = match element {
            Element::Frame { rect, tile } => tile.fallback(*rect)[0].0,
            _ => element.visible_rect(),
        };
        if !cover.overlaps(&bounds) {
            continue;
        }
        for piece in pending.drain(..) {
            let overlap = piece.intersection(&cover);
            if show && !overlap.is_empty() {
                visible.push(overlap);
            }
            subtract_rect(piece, cover, &mut next);
        }
        std::mem::swap(&mut pending, &mut next);
        if pending.is_empty() || pending.len() + visible.len() > 64 {
            return visible;
        }
    }
    visible.extend(pending);
    visible
}

fn push_titlebar(
    elements: &mut Vec<Element>,
    window: &Window,
    bar: Rect,
    hover: Option<crate::model::frame::Part>,
    palette: crate::model::frame::Palette,
    agent: Option<u32>,
) {
    use crate::model::frame::{Part, buttons};
    let slot = |index: i32| {
        let rect = Rect::new(bar.x + 10 + index * 24, bar.y + 7, 16, 16);
        let end = rect.x + rect.width;
        (bar.x + bar.width >= end + 10 && buttons(bar, window.mode).all(|(_, r)| r.x >= end + 6)).then_some(rect)
    };
    let sign = agent.map(|agent| palette.sign(agent)).and_then(|colour| {
        let rect = slot(1).or_else(|| slot(0))?;
        Some(Element::Glyph {
            rect,
            colour,
            glyph: Glyph::Agent,
        })
    });
    if let Some(rect) = slot(0).filter(|_| sign.is_none() || slot(1).is_some()) {
        elements.push(Element::Icon {
            rect,
            surface: window.surface,
            serial: window.icon_serial,
        });
    }
    elements.extend(sign);
    for (part, rect) in buttons(bar, window.mode) {
        let (fill, ink) = palette.control(part, hover == Some(part));
        if fill != palette.surface {
            elements.push(Element::Solid { rect, colour: fill });
        }
        let mut line = |x, y, width, height, colour| {
            elements.push(Element::Solid {
                rect: Rect::new(rect.x + x, rect.y + y, width, height),
                colour,
            });
        };
        match part {
            Part::Minimize => line(5, 10, 10, 1, ink),
            Part::Maximize | Part::Tile => {
                line(5, 5, 10, 10, ink);
                line(6, 6, 8, 8, fill);
                if part == Part::Tile {
                    line(9, 6, 1, 8, ink);
                    line(10, 9, 4, 1, ink);
                }
            }
            Part::Restore => {
                for (x, y) in [(7, 4), (4, 7)] {
                    line(x, y, 9, 9, ink);
                    line(x + 1, y + 1, 7, 7, fill);
                }
            }
            Part::Close => elements.push(Element::Glyph {
                rect,
                colour: ink,
                glyph: Glyph::Close,
            }),
            Part::Move | Part::Resize(_) => {}
        }
    }
}

/// Pushes a frame's border outside `rect`, with the Agent's ring outside it
/// on a thread's window. Together they stay within [`FRAME_WIDTH`].
fn push_rings(elements: &mut Vec<Element>, rect: Rect, width: i32, colour: u32, agent: Option<u32>) {
    let own = match agent {
        Some(agent) => {
            let own = width.min(FRAME_WIDTH - AGENT_RING);
            push_border(elements, rect, own + AGENT_RING, agent);
            own
        }
        None => width,
    };
    push_border(elements, rect, own, colour);
}

fn push_border(elements: &mut Vec<Element>, rect: Rect, width: i32, colour: u32) {
    if width == 0 {
        return;
    }
    for rect in [
        Rect::new(rect.x - width, rect.y - width, rect.width + 2 * width, width),
        Rect::new(rect.x - width, rect.y + rect.height, rect.width + 2 * width, width),
        Rect::new(rect.x - width, rect.y, width, rect.height),
        Rect::new(rect.x + rect.width, rect.y, width, rect.height),
    ] {
        elements.push(Element::Solid { rect, colour });
    }
}

/// Four sides of thickness `width` just inside a rectangle, clamped safely for
/// small rectangles.
fn frame_inside_width(rect: Rect, width: i32) -> [Rect; 4] {
    let w = width.max(0).min(rect.width).min(rect.height);
    let inner_h = (rect.height - 2 * w).max(0);
    [
        Rect::new(rect.x, rect.y, rect.width, w),
        Rect::new(rect.x, rect.y + rect.height - w, rect.width, w),
        Rect::new(rect.x, rect.y + w, w, inner_h),
        Rect::new(rect.x + rect.width - w, rect.y + w, w, inner_h),
    ]
}

/// Fills `bounds` around `inner` with `fill`, and draws a line of `line` one
/// unit outside `inner`'s edge: how an Agent's workspace that is smaller than
/// its display is shown on it.
fn push_surround(inner: Rect, bounds: Rect, fill: u32, line: u32, elements: &mut Vec<Element>) {
    let outer = Rect::new(inner.x - 1, inner.y - 1, inner.width + 2, inner.height + 2);
    let bands = [
        Rect::new(bounds.x, bounds.y, bounds.width, outer.y - bounds.y),
        Rect::new(
            bounds.x,
            outer.y + outer.height,
            bounds.width,
            bounds.y + bounds.height - (outer.y + outer.height),
        ),
        Rect::new(bounds.x, outer.y, outer.x - bounds.x, outer.height),
        Rect::new(
            outer.x + outer.width,
            outer.y,
            bounds.x + bounds.width - (outer.x + outer.width),
            outer.height,
        ),
    ];
    for band in bands {
        let band = band.intersection(&bounds);
        if !band.is_empty() {
            elements.push(Element::Solid {
                rect: band,
                colour: fill,
            });
        }
    }
    let edges = [
        Rect::new(outer.x, outer.y, outer.width, 1),
        Rect::new(outer.x, outer.y + outer.height - 1, outer.width, 1),
        Rect::new(outer.x, outer.y + 1, 1, outer.height - 2),
        Rect::new(outer.x + outer.width - 1, outer.y + 1, 1, outer.height - 2),
    ];
    for edge in edges {
        let edge = edge.intersection(&bounds);
        if !edge.is_empty() {
            elements.push(Element::Solid {
                rect: edge,
                colour: line,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lock::LOCKED_BACKGROUND, model::windows::BACKGROUND};

    #[test]
    fn a_mirror_shows_the_pointer_and_lock_screen_but_never_a_trusted_ask() {
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (1280, 800), 60_000);
        state
            .raise_yolo_mode_ask(crate::model::yolo::YoloDuration::OneHour)
            .unwrap();
        let live = state.scene_with_cursor(output).unwrap();
        assert!(live.elements.iter().any(|e| matches!(e, Element::Ask { .. })));
        let mirror = state.mirror_scene(output).unwrap();
        assert_eq!(
            mirror.elements,
            state.recording_scene(output, None, true).unwrap().elements
        );
        assert_ne!(
            mirror.elements,
            state.recording_scene(output, None, false).unwrap().elements
        );
        assert!(
            !mirror
                .elements
                .iter()
                .any(|e| matches!(e, Element::Ask { .. } | Element::Scrim { .. }))
        );
        state.lock("test");
        let locked = state.mirror_scene(output).unwrap();
        assert_eq!(locked.elements, state.scene_with_cursor(output).unwrap().elements);
        assert_eq!(locked.background, LOCKED_BACKGROUND);
        assert!(state.recording_scene(output, None, true).is_none());
    }

    #[test]
    fn a_fitted_scene_rescales_surface_clips_and_shared_edges_together() {
        let scene = Scene {
            output: None,
            size: (6144, 2560),
            background: BACKGROUND,
            elements: vec![
                Element::Surface {
                    surface: 1,
                    rect: Rect::new(-128, -32, 3200, 2592),
                    clip: Some(Rect::new(0, 0, 3072, 2560)),
                },
                Element::Solid {
                    rect: Rect::new(3072, 0, 3072, 2560),
                    colour: FRAME_FOCUSED,
                },
            ],
        };
        let small = scene.fitted((1920, 1080));
        assert_eq!(small.size, (1920, 800));
        assert_eq!(small.elements[0].visible_rect(), Rect::new(0, 0, 960, 800));
        assert_eq!(small.elements[1].visible_rect(), Rect::new(960, 0, 960, 800));
        assert_eq!(small.clone().fitted((3840, 2160)), small);
    }

    #[test]
    fn nullkeel_palette_colours() {
        assert_eq!(FRAME_FOCUSED, 0xff49_d7e8);
        assert_eq!(FRAME_UNFOCUSED, 0xff36_4957);
        assert_eq!(LOCKED_BACKGROUND, 0xff03_0b13);
        assert_eq!(BACKGROUND, 0xff08_0d12);
        assert_eq!(POINTER_COLOUR, 0xffd8_e5ec);
    }

    #[test]
    fn the_agents_pointer_keeps_one_size_and_its_tips_pixel_wherever_it_is_at_every_scale() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (4000, 3000), 60_000);
        for scale in (120..=360).step_by(6) {
            state.set_output_scale(output, scale).unwrap();
            for at in 0..240 {
                let tip = (at, 400 - at);
                let mut scene = state.scene(output).unwrap();
                scene.elements = vec![Element::Glyph {
                    rect: agent_pointer::placed(tip, crate::model::output::SCALE_ONE),
                    colour: FRAME_FOCUSED,
                    glyph: Glyph::AgentPointer,
                }];
                let shown = state.in_pixels(output, scene).elements[0].visible_rect();
                let marked = scale_rect(Rect::new(tip.0, tip.1, 1, 1), scale);
                assert_eq!(
                    shown,
                    agent_pointer::placed((marked.x, marked.y), scale),
                    "{scale} {tip:?}"
                );
            }
        }
    }
}
