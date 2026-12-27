use std::{io, rc::Rc};

use fulcrum_sys::{
    drm::{
        Change, Connector, Device, DumbBuffer, FORMAT_ARGB8888, FORMAT_XRGB8888, ModeInfo, OBJECT_CONNECTOR,
        OBJECT_CRTC, OBJECT_PLANE, Plane,
    },
    gbm,
    gles::{Dmabuf, DmabufPlane, Gles, Target},
};

use super::Tty;
use crate::{
    State, log,
    model::{damage::DamageTracker, render::Renderer},
    xcursor::CursorImage,
};

/// The property IDs a monitor's commits set.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Props {
    pub(super) crtc_mode: u32,
    pub(super) crtc_active: u32,
    pub(super) connector_crtc: u32,
    pub(super) plane_fb: u32,
    pub(super) plane_crtc: u32,
    pub(super) plane_in_fence_fd: Option<u32>,
    pub(super) src_x: u32,
    pub(super) src_y: u32,
    pub(super) src_w: u32,
    pub(super) src_h: u32,
    pub(super) crtc_x: u32,
    pub(super) crtc_y: u32,
    pub(super) crtc_w: u32,
    pub(super) crtc_h: u32,
}

#[derive(Clone, Copy)]
pub(super) struct Scanout {
    connector: u32,
    pub(super) crtc: u32,
    pub(super) plane: u32,
    pub(super) props: Props,
}

impl Scanout {
    pub(super) fn disable_changes(&self) -> [Change; 5] {
        [
            (self.connector, self.props.connector_crtc, 0),
            (self.crtc, self.props.crtc_active, 0),
            (self.crtc, self.props.crtc_mode, 0),
            (self.plane, self.props.plane_fb, 0),
            (self.plane, self.props.plane_crtc, 0),
        ]
    }

    pub(super) fn find<'a>(
        device: &Device,
        connector: &Connector,
        crtcs: &[u32],
        planes: &[Plane],
        used: impl Iterator<Item = &'a Self> + Clone,
    ) -> io::Result<(usize, Self)> {
        let possible = connector
            .encoders
            .iter()
            .filter_map(|encoder| device.encoder_crtcs(*encoder).ok())
            .fold(0, |mask, crtcs| mask | crtcs);
        let (index, crtc, plane) = crtcs
            .iter()
            .copied()
            .enumerate()
            .take(u32::BITS as usize)
            .filter(|(index, crtc)| possible & (1 << index) != 0 && !used.clone().any(|route| route.crtc == *crtc))
            .find_map(|(index, crtc)| {
                planes
                    .iter()
                    .find(|plane| {
                        plane.possible_crtcs & (1 << index) != 0
                            && !used.clone().any(|route| route.plane == plane.id)
                            && device
                                .properties(plane.id, OBJECT_PLANE)
                                .is_ok_and(|props| props.iter().any(|(name, _, value)| name == "type" && *value == 1))
                    })
                    .map(|plane| (index, crtc, plane.id))
            })
            .ok_or_else(|| io::Error::other("no free CRTC with a primary plane"))?;
        let find = |object, kind, name: &str| -> io::Result<u32> {
            device
                .properties(object, kind)?
                .into_iter()
                .find(|(property, _, _)| property == name)
                .map(|(_, id, _)| id)
                .ok_or_else(|| io::Error::other(format!("no {name} property")))
        };
        let props = Props {
            crtc_mode: find(crtc, OBJECT_CRTC, "MODE_ID")?,
            crtc_active: find(crtc, OBJECT_CRTC, "ACTIVE")?,
            connector_crtc: find(connector.id, OBJECT_CONNECTOR, "CRTC_ID")?,
            plane_fb: find(plane, OBJECT_PLANE, "FB_ID")?,
            plane_crtc: find(plane, OBJECT_PLANE, "CRTC_ID")?,
            plane_in_fence_fd: find(plane, OBJECT_PLANE, "IN_FENCE_FD").ok(),
            src_x: find(plane, OBJECT_PLANE, "SRC_X")?,
            src_y: find(plane, OBJECT_PLANE, "SRC_Y")?,
            src_w: find(plane, OBJECT_PLANE, "SRC_W")?,
            src_h: find(plane, OBJECT_PLANE, "SRC_H")?,
            crtc_x: find(plane, OBJECT_PLANE, "CRTC_X")?,
            crtc_y: find(plane, OBJECT_PLANE, "CRTC_Y")?,
            crtc_w: find(plane, OBJECT_PLANE, "CRTC_W")?,
            crtc_h: find(plane, OBJECT_PLANE, "CRTC_H")?,
        };
        Ok((
            index,
            Self {
                connector: connector.id,
                crtc,
                plane,
                props,
            },
        ))
    }
}

pub(super) struct Monitor {
    pub(super) output: u64,
    pub(super) name: String,
    pub(super) scanout: Scanout,
    pub(super) mode: ModeInfo,
    pub(super) mode_blob: u32,
    pub(super) buffers: Buffers,
    /// Which buffer the display shows.
    pub(super) front: usize,
    /// The next commit must set the mode, as after a switch back.
    pub(super) needs_modeset: bool,
    pub(super) flip_pending: bool,
    pub(super) in_fence_supported: bool,
    pub(super) pending_fence: Option<u64>,
    /// What each frame changed, for the GPU to draw only that.
    pub(super) damage: DamageTracker,
    /// The plane the pointer is shown on, where the display has one.
    pub(super) cursor: Option<CursorPlane>,
    /// How many frames have been drawn.
    pub(super) frames: u64,
    /// The modes the monitor can show.
    pub(super) modes: Vec<ModeInfo>,
    pub(super) initial_fallbacks: Vec<(i32, i32, i32)>,
    /// The buffers of the mode it showed before, until a commit of the new
    /// one has replaced them on the display.
    pub(super) retired: Option<Buffers>,
}

/// An image the cursor plane shows, and where its corner is.
pub(super) type CursorShown = (Rc<CursorImage>, (i32, i32));

pub(super) enum CursorState {
    Active(Option<CursorShown>),
    Disabling,
    AwaitingDisableFlip,
}

impl CursorState {
    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    pub(super) fn shows(&self, wanted: Option<&CursorShown>) -> bool {
        match (self, wanted) {
            (Self::Active(None), None) => true,
            (Self::Active(Some((image, at))), Some((wanted, wanted_at))) => {
                Rc::ptr_eq(image, wanted) && at == wanted_at
            }
            _ => false,
        }
    }

    pub(super) fn committed(&mut self, wanted: Option<CursorShown>) {
        *self = if self.active() {
            Self::Active(wanted)
        } else {
            Self::AwaitingDisableFlip
        };
    }

    pub(super) fn reset(&mut self) {
        *self = if self.active() {
            Self::Active(None)
        } else {
            Self::Disabling
        };
    }
}

/// The plane the display shows the pointer on, above the frame: moving the
/// pointer moves the plane, and redraws no frame.
pub(super) struct CursorPlane {
    plane: u32,
    fb: u32,
    crtc: u32,
    src: [u32; 4],
    dst: [u32; 4],
    /// `HOTSPOT_X` and `HOTSPOT_Y`, which a virtual GPU's cursor plane has:
    /// its host draws the cursor, and needs the point that is the pointer.
    hotspot: Option<[u32; 2]>,
    /// The size of buffer it takes.
    pub(super) size: (u32, u32),
    buffers: [DumbBuffer; 2],
    /// Which buffer it shows.
    pub(super) front: usize,
    pub(super) state: CursorState,
}

impl CursorPlane {
    fn release(self, device: &Device) {
        for buffer in self.buffers {
            device.destroy(buffer);
        }
    }

    fn disable_changes(&self) -> [Change; 2] {
        [(self.plane, self.fb, 0), (self.plane, self.crtc, 0)]
    }

    /// The changes that make it show what is wanted, on `crtc`. A new image
    /// is written into the buffer it does not show: true if one was.
    pub(super) fn changes(&mut self, crtc: u32, wanted: Option<&CursorShown>, changes: &mut Vec<Change>) -> bool {
        let Some((image, at)) = wanted else {
            changes.extend(self.disable_changes());
            return false;
        };
        let same_image = matches!(&self.state, CursorState::Active(Some((showing, _))) if Rc::ptr_eq(showing, image));
        let mut buffer = self.front;
        if !same_image {
            buffer = 1 - self.front;
            let (width, height) = self.size;
            let mut pixels = vec![0u32; (width * height) as usize];
            let picture = &image.image;
            for row in 0..picture.height.min(height as i32) {
                let from = (row * picture.width) as usize;
                let to = row as usize * width as usize;
                let count = picture.width.min(width as i32) as usize;
                pixels[to..to + count].copy_from_slice(&picture.pixels[from..from + count]);
            }
            self.buffers[buffer].write(&pixels, width);
        }
        let (width, height) = (u64::from(self.size.0), u64::from(self.size.1));
        // Plane positions are signed values bit-cast to u64 for DRM atomic properties.
        let position = |value: i32| i64::from(value) as u64;
        changes.extend([
            (self.plane, self.fb, u64::from(self.buffers[buffer].framebuffer)),
            (self.plane, self.crtc, u64::from(crtc)),
            (self.plane, self.src[0], 0),
            (self.plane, self.src[1], 0),
            (self.plane, self.src[2], width << 16),
            (self.plane, self.src[3], height << 16),
            (self.plane, self.dst[0], position(at.0)),
            (self.plane, self.dst[1], position(at.1)),
            (self.plane, self.dst[2], width),
            (self.plane, self.dst[3], height),
        ]);
        if let Some([x, y]) = self.hotspot {
            changes.extend([
                (self.plane, x, image.hotspot.0.max(0) as u64),
                (self.plane, y, image.hotspot.1.max(0) as u64),
            ]);
        }
        !same_image
    }
}

/// A monitor's two buffers: the one it shows, and the one drawn next.
pub(super) enum Buffers {
    /// Drawn by the CPU renderer.
    Dumb([DumbBuffer; 2]),
    /// Drawn by the GLES renderer.
    Gpu([GpuBuffer; 2]),
}

impl Buffers {
    /// The framebuffer of one of the two.
    pub(super) fn framebuffer(&self, index: usize) -> u32 {
        match self {
            Buffers::Dumb(buffers) => buffers[index].framebuffer,
            Buffers::Gpu(buffers) => buffers[index].framebuffer,
        }
    }
}

/// What a commit sets to show a monitor's primary plane on its CRTC, in a
/// mode of `size` held by the blob `mode_blob`.
pub(super) fn modeset(monitor: &Scanout, size: (u32, u32), mode_blob: u32) -> [Change; 12] {
    let props = monitor.props;
    let (width, height) = (u64::from(size.0), u64::from(size.1));
    [
        (monitor.crtc, props.crtc_mode, u64::from(mode_blob)),
        (monitor.crtc, props.crtc_active, 1),
        (monitor.connector, props.connector_crtc, u64::from(monitor.crtc)),
        (monitor.plane, props.plane_crtc, u64::from(monitor.crtc)),
        (monitor.plane, props.src_x, 0),
        (monitor.plane, props.src_y, 0),
        (monitor.plane, props.src_w, width << 16),
        (monitor.plane, props.src_h, height << 16),
        (monitor.plane, props.crtc_x, 0),
        (monitor.plane, props.crtc_y, 0),
        (monitor.plane, props.crtc_w, width),
        (monitor.plane, props.crtc_h, height),
    ]
}

pub(super) fn dumb_pair(device: &Device, width: u32, height: u32, format: u32) -> io::Result<[DumbBuffer; 2]> {
    let first = device.dumb_buffer_in(width, height, format)?;
    match device.dumb_buffer_in(width, height, format) {
        Ok(second) => Ok([first, second]),
        Err(error) => {
            device.destroy(first);
            Err(error)
        }
    }
}

pub(super) fn release(device: &Device, buffers: Buffers) {
    match buffers {
        Buffers::Dumb([first, second]) => {
            device.destroy(first);
            device.destroy(second);
        }
        Buffers::Gpu(buffers) => {
            for buffer in buffers {
                device.remove_framebuffer(buffer.framebuffer);
            }
        }
    }
}

/// A GBM buffer the display scans out, and the target the GPU draws it as.
pub(super) struct GpuBuffer {
    // Declare `target` before `_buffer` so Rust drops the EGL target before its GBM buffer.
    pub(super) target: Target,
    _buffer: gbm::Buffer,
    pub(super) framebuffer: u32,
    /// The frame it holds, by the monitor's count: none until drawn.
    pub(super) holds: Option<u64>,
}

/// The GPU, where it draws the monitors' frames.
pub(super) struct Gpu {
    pub(super) gbm: gbm::Device,
    pub(super) renderer: Renderer,
}

impl Gpu {
    pub(super) fn new(device: &Device) -> io::Result<Gpu> {
        let gbm = gbm::Device::new(device.fd().try_clone_to_owned()?)?;
        let gles = Gles::on_gbm(&gbm)?;
        Ok(Gpu {
            gbm,
            renderer: Renderer::new(gles),
        })
    }

    /// Two buffers the display can show and the GPU can draw into.
    pub(super) fn buffers(&self, device: &Device, width: u32, height: u32) -> io::Result<[GpuBuffer; 2]> {
        let make = || -> io::Result<GpuBuffer> {
            let buffer = self.gbm.create_buffer(
                width,
                height,
                FORMAT_XRGB8888,
                &[],
                gbm::USE_SCANOUT | gbm::USE_RENDERING,
            )?;
            let planes = buffer.planes();
            let dmabuf = Dmabuf {
                width: width as i32,
                height: height as i32,
                format: FORMAT_XRGB8888,
                modifier: buffer.modifier(),
                planes: planes
                    .iter()
                    .enumerate()
                    .map(|(index, plane)| {
                        Ok(DmabufPlane {
                            fd: buffer.export(index)?,
                            offset: plane.offset,
                            stride: plane.stride,
                        })
                    })
                    .collect::<io::Result<_>>()?,
            };
            let target = self.renderer.gles().target(&dmabuf)?;
            let modifier =
                (device.supports_modifiers() && buffer.modifier() != gbm::MODIFIER_INVALID).then(|| buffer.modifier());
            let layout: Vec<(u32, u32, u32)> = planes
                .iter()
                .map(|plane| (plane.handle, plane.stride, plane.offset))
                .collect();
            let framebuffer = device.add_framebuffer(width, height, FORMAT_XRGB8888, &layout, modifier)?;
            Ok(GpuBuffer {
                target,
                _buffer: buffer,
                framebuffer,
                holds: None,
            })
        };
        let first = make()?;
        match make() {
            Ok(second) => Ok([first, second]),
            Err(error) => {
                device.remove_framebuffer(first.framebuffer);
                Err(error)
            }
        }
    }
}

impl Tty {
    /// Lights every connected monitor that is not lit, and lets go of every
    /// one that is gone.
    pub(super) fn scan(&mut self, state: &mut State) {
        let Ok((crtcs, connectors)) = self.device.resources() else {
            return;
        };
        let connected: Vec<_> = connectors
            .iter()
            .filter_map(|id| self.device.connector(*id).ok())
            .filter(|connector| connector.connected && !connector.modes.is_empty())
            .collect();
        let gone: Vec<usize> = self
            .monitors
            .iter()
            .enumerate()
            .filter(|(_, monitor)| {
                !connected
                    .iter()
                    .any(|connector| connector.id == monitor.scanout.connector)
            })
            .map(|(index, _)| index)
            .rev()
            .collect();
        for index in gone {
            let monitor = self.monitors.remove(index);
            log::info!("output disconnected name={}", monitor.name);
            if let Some(source) = monitor.pending_fence {
                super::cancel_pending_commit(&mut self.fences, state, source);
            }
            self.turn_off(&monitor);
            self.device.destroy_blob(monitor.mode_blob);
            state.remove_output(monitor.output);
            release(&self.device, monitor.buffers);
            if let Some(retired) = monitor.retired {
                release(&self.device, retired);
            }
            if let Some(cursor) = monitor.cursor {
                cursor.release(&self.device);
            }
        }
        let planes = self.device.planes().unwrap_or_default();
        for connector in connected {
            let identity = self.identity(&connector);
            let lit = self
                .monitors
                .iter()
                .position(|monitor| monitor.scanout.connector == connector.id);
            let shown = lit.map(|index| (self.monitors[index].modes.as_slice(), self.monitors[index].mode));
            let key = state.layout_key(&identity, &connector.name());
            let mode = match hotplug(shown, &connector.modes, state.saved_mode(&key), connector.mm_size) {
                Hotplug::Keep => continue,
                Hotplug::Retake(switch_to) => {
                    if let Some(index) = lit {
                        self.retake_modes(state, index, &connector, switch_to);
                    }
                    continue;
                }
                Hotplug::Light(mode) => mode,
            };
            let (index, scanout) = match Scanout::find(
                &self.device,
                &connector,
                &crtcs,
                &planes,
                self.monitors.iter().map(|monitor| &monitor.scanout),
            ) {
                Ok(route) => route,
                Err(error) => {
                    log::warning!("could not light {}: {error}", connector.name());
                    continue;
                }
            };
            let taken: Vec<u32> = self
                .monitors
                .iter()
                .filter_map(|monitor| monitor.cursor.as_ref().map(|cursor| cursor.plane))
                .collect();
            let cursor = planes
                .iter()
                .find(|plane| {
                    plane.possible_crtcs & (1 << index) != 0
                        && !taken.contains(&plane.id)
                        && self
                            .device
                            .properties(plane.id, OBJECT_PLANE)
                            .is_ok_and(|props| props.iter().any(|(name, _, value)| name == "type" && *value == 2))
                })
                .map(|plane| plane.id);
            let mut attempts = initial_modes(&connector.modes, mode).into_iter();
            while let Some(candidate) = attempts.next() {
                match self.light(state, &connector, scanout, cursor, candidate, &identity) {
                    Ok(mut monitor) => {
                        if candidate != mode {
                            state.preserve_saved_mode(monitor.output);
                        }
                        monitor.initial_fallbacks = attempts.map(|mode| mode_triple(&mode)).collect();
                        self.monitors.push(monitor);
                        break;
                    }
                    Err(error) => log::warning!("could not light {}: {error}", connector.name()),
                }
            }
        }
    }

    fn identity(&self, connector: &Connector) -> String {
        self.device
            .edid(connector.id)
            .and_then(|edid| crate::edid::identity(&edid))
            .unwrap_or_else(|| connector.name())
    }

    /// Takes the modes a lit monitor offers now, and shows it in
    /// `switch_to` where that is given.
    fn retake_modes(&mut self, state: &mut State, index: usize, connector: &Connector, switch_to: Option<ModeInfo>) {
        let monitor = &mut self.monitors[index];
        monitor.modes.clone_from(&connector.modes);
        let output = monitor.output;
        state.set_output_modes(output, connector.modes.iter().map(mode_triple).collect());
        if let Some(mode) = switch_to {
            let modes = initial_modes(&connector.modes, mode);
            self.monitors[index].initial_fallbacks =
                state.retake_output_modes(self, output, modes.iter().map(mode_triple));
        } else if monitor.needs_modeset && !monitor.initial_fallbacks.is_empty() {
            monitor.initial_fallbacks = initial_modes(&monitor.modes, monitor.mode)
                .iter()
                .skip(1)
                .map(mode_triple)
                .collect();
        }
    }

    fn light(
        &mut self,
        state: &mut State,
        connector: &Connector,
        scanout: Scanout,
        cursor: Option<u32>,
        mode: ModeInfo,
        identity: &str,
    ) -> io::Result<Monitor> {
        let (width, height) = (u32::from(mode.hdisplay), u32::from(mode.vdisplay));
        let name = connector.name();
        let (buffers, mode_blob) = self.prepare_mode(&scanout, &name, &mode, None)?;
        let cursor = match (cursor, &buffers) {
            (Some(id), Buffers::Gpu(_)) => match self.cursor_plane(id) {
                Ok(plane) => Some(plane),
                Err(error) => {
                    log::warning!("the pointer is drawn with the frame on {}: {error}", connector.name());
                    None
                }
            },
            _ => None,
        };
        let refresh = mode.refresh_millihertz();
        let output = state.add_output(&name, (width as i32, height as i32), refresh);
        let modes = connector.modes.iter().map(mode_triple).collect();
        state.identify_output(output, identity, modes, connector.mm_size);
        let pointer = if cursor.is_some() { "cursor-plane" } else { "frame" };
        log::info!("output connected name={name} size={width}x{height} refresh={refresh} pointer={pointer}");
        Ok(Monitor {
            output,
            name,
            scanout,
            mode,
            mode_blob,
            buffers,
            front: 1,
            needs_modeset: true,
            flip_pending: false,
            in_fence_supported: scanout.props.plane_in_fence_fd.is_some(),
            pending_fence: None,
            damage: DamageTracker::default(),
            frames: 0,
            cursor,
            modes: connector.modes.clone(),
            initial_fallbacks: Vec::new(),
            retired: None,
        })
    }

    pub(super) fn prepare_mode(
        &self,
        scanout: &Scanout,
        name: &str,
        mode: &ModeInfo,
        cursor: Option<&CursorPlane>,
    ) -> io::Result<(Buffers, u32)> {
        let (width, height) = (u32::from(mode.hdisplay), u32::from(mode.vdisplay));
        let gpu_buffers = self.gpu.as_ref().map(|gpu| gpu.buffers(&self.device, width, height));
        let buffers = match gpu_buffers {
            Some(Ok(buffers)) => Buffers::Gpu(buffers),
            other => {
                if let Some(Err(error)) = other {
                    log::warning!("the GPU cannot draw {name}, so the CPU does: {error}");
                }
                Buffers::Dumb(dumb_pair(&self.device, width, height, FORMAT_XRGB8888)?)
            }
        };
        let mode_blob = match self.device.mode_blob(mode) {
            Ok(blob) => blob,
            Err(error) => {
                release(&self.device, buffers);
                return Err(error);
            }
        };
        let mut trial = vec![(scanout.plane, scanout.props.plane_fb, u64::from(buffers.framebuffer(0)))];
        trial.extend(modeset(scanout, (width, height), mode_blob));
        if let Some(cursor) = cursor
            && !cursor.state.active()
        {
            trial.extend(cursor.disable_changes());
        }
        if let Err(error) = self.device.commit(&trial, true, true)
            && error.kind() != io::ErrorKind::PermissionDenied
        {
            release(&self.device, buffers);
            self.device.destroy_blob(mode_blob);
            return Err(error);
        }
        Ok((buffers, mode_blob))
    }

    /// A cursor plane's properties and two buffers of the size it takes.
    fn cursor_plane(&self, plane: u32) -> io::Result<CursorPlane> {
        let find = |name: &str| -> io::Result<u32> {
            self.device
                .properties(plane, OBJECT_PLANE)?
                .into_iter()
                .find(|(property, _, _)| property == name)
                .map(|(_, id, _)| id)
                .ok_or_else(|| io::Error::other(format!("no {name} property")))
        };
        let size = self.device.cursor_size();
        Ok(CursorPlane {
            plane,
            fb: find("FB_ID")?,
            crtc: find("CRTC_ID")?,
            src: [find("SRC_X")?, find("SRC_Y")?, find("SRC_W")?, find("SRC_H")?],
            dst: [find("CRTC_X")?, find("CRTC_Y")?, find("CRTC_W")?, find("CRTC_H")?],
            hotspot: find("HOTSPOT_X").and_then(|x| Ok([x, find("HOTSPOT_Y")?])).ok(),
            size,
            buffers: dumb_pair(&self.device, size.0, size.1, FORMAT_ARGB8888)?,
            front: 0,
            state: CursorState::Active(None),
        })
    }

    fn turn_off(&self, monitor: &Monitor) {
        let mut changes = monitor.scanout.disable_changes().to_vec();
        // A plane may not stay on a CRTC that is off.
        if let Some(cursor) = &monitor.cursor {
            changes.extend(cursor.disable_changes());
        }
        if let Err(error) = self.device.commit(&changes, true, false) {
            log::warning!("could not turn {} off: {error}", monitor.name);
        }
    }
}

/// A mode's width, height, and refresh in millihertz.
pub(super) fn mode_triple(mode: &ModeInfo) -> (i32, i32, i32) {
    (
        i32::from(mode.hdisplay),
        i32::from(mode.vdisplay),
        mode.refresh_millihertz(),
    )
}

fn pick_mode(modes: &[ModeInfo], saved: Option<(i32, i32, i32)>, mm: (u32, u32)) -> Option<ModeInfo> {
    if let Some((width, height, refresh)) = saved
        && let Some(mode) = modes.iter().find(|mode| {
            let (w, h, r) = mode_triple(mode);
            (w, h) == (width, height) && (refresh == 0 || r == refresh)
        })
    {
        return Some(*mode);
    }
    let Some(preferred) = modes.iter().find(|mode| mode.preferred()) else {
        return modes.first().copied();
    };
    let matches =
        |mode: &ModeInfo| crate::default_scale::shape_matches((i32::from(mode.hdisplay), i32::from(mode.vdisplay)), mm);
    if saved.is_none() && matches(preferred) == Some(false) {
        return modes
            .iter()
            .filter(|mode| matches(mode) == Some(true))
            .max_by_key(|mode| {
                (
                    u32::from(mode.hdisplay) * u32::from(mode.vdisplay),
                    mode.refresh_millihertz(),
                )
            })
            .or(Some(preferred))
            .copied();
    }
    Some(*preferred)
}

fn initial_modes(modes: &[ModeInfo], picked: ModeInfo) -> Vec<ModeInfo> {
    let mut attempts = vec![picked];
    for mode in [modes.iter().find(|mode| mode.preferred()), modes.first()]
        .into_iter()
        .flatten()
    {
        if !attempts.contains(mode) {
            attempts.push(*mode);
        }
    }
    attempts
}

#[derive(Debug, PartialEq, Eq)]
enum CommitRecovery {
    WaitForSession,
    RecoverMode,
    DrawCursor,
    RetryFrame,
}

fn commit_recovery(
    error: io::ErrorKind,
    needs_modeset: bool,
    can_switch: bool,
    cursor: Option<&mut CursorState>,
) -> CommitRecovery {
    let active = cursor.filter(|cursor| cursor.active());
    if error == io::ErrorKind::PermissionDenied {
        CommitRecovery::WaitForSession
    } else if needs_modeset && (can_switch || active.is_none()) {
        CommitRecovery::RecoverMode
    } else if let Some(cursor) = active {
        *cursor = CursorState::Disabling;
        CommitRecovery::DrawCursor
    } else {
        CommitRecovery::RetryFrame
    }
}

impl Monitor {
    pub(super) fn finish_flip(&mut self, device: &Device) {
        self.flip_pending = false;
        if let Some(cursor) = self
            .cursor
            .take_if(|cursor| matches!(cursor.state, CursorState::AwaitingDisableFlip))
        {
            cursor.release(device);
        }
    }

    pub(super) fn commit_failed(&mut self, state: &State, error: &io::Error) {
        log::warning!("could not show a frame on {}: {error}", self.name);
        let output = self.output;
        let trial = state
            .outputs()
            .iter()
            .find(|o| o.number == output)
            .and_then(|o| o.trial.as_ref());
        let can_switch = trial.map_or(!self.initial_fallbacks.is_empty(), |trial| !trial.reverting());
        let cursor = self.cursor.as_mut().map(|cursor| &mut cursor.state);
        match commit_recovery(error.kind(), self.needs_modeset, can_switch, cursor) {
            CommitRecovery::WaitForSession => {}
            CommitRecovery::RetryFrame => {
                state
                    .remote()
                    .send(Box::new(move |state| state.schedule_frame_retry(output)));
            }
            CommitRecovery::RecoverMode => {
                let attempt = trial.map(|trial| trial.timer);
                let failed = mode_triple(&self.mode);
                let fallbacks = self.initial_fallbacks.clone();
                state.remote().send(Box::new(move |state| {
                    state.recover_failed_modeset(output, failed, attempt, &fallbacks);
                }));
            }
            CommitRecovery::DrawCursor => {
                log::warning!("the pointer is drawn with the frame on {}", self.name);
                state.remote().send(Box::new(move |state| state.queue_redraw(output)));
            }
        }
    }
}

/// What a hotplug does to a connected monitor.
#[derive(Debug, PartialEq, Eq)]
enum Hotplug {
    /// Light it, in this mode.
    Light(ModeInfo),
    /// Leave it as it is.
    Keep,
    /// Take the modes it offers now, as when the window a virtual machine
    /// shows its display in is resized, and show it in this one where given.
    Retake(Option<ModeInfo>),
}

/// What a hotplug does to a monitor that offers `offered`, where `shown`
/// is the modes it offered and the mode it shows if it is lit, and `saved`
/// is the mode the layout keeps for it.
fn hotplug(
    shown: Option<(&[ModeInfo], ModeInfo)>,
    offered: &[ModeInfo],
    saved: Option<(i32, i32, i32)>,
    mm: (u32, u32),
) -> Hotplug {
    let picked = pick_mode(offered, saved, mm);
    match (shown, picked) {
        (None, Some(mode)) => Hotplug::Light(mode),
        (None, None) => Hotplug::Keep,
        (Some((modes, _)), _) if modes == offered => Hotplug::Keep,
        (Some((_, current)), picked) => Hotplug::Retake(picked.filter(|mode| *mode != current)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_display_releases_its_connector_before_another_uses_the_crtc() {
        let route = Scanout {
            connector: 1,
            crtc: 2,
            plane: 3,
            props: Props {
                connector_crtc: 4,
                crtc_active: 5,
                crtc_mode: 6,
                plane_fb: 7,
                plane_crtc: 4,
                ..Props::default()
            },
        };
        let off = route.disable_changes();
        for (object, property, _) in modeset(&route, (1920, 1080), 10)
            .into_iter()
            .filter(|(_, property, _)| *property != 0)
        {
            assert!(off.contains(&(object, property, 0)));
        }
        assert!(off.contains(&(route.plane, route.props.plane_fb, 0)));
    }

    fn mode(width: u16, height: u16, vrefresh: u32, preferred: bool) -> ModeInfo {
        ModeInfo {
            hdisplay: width,
            vdisplay: height,
            vrefresh,
            kind: if preferred { 1 << 3 } else { 0 },
            ..ModeInfo::default()
        }
    }

    #[test]
    fn a_recoverable_modeset_refusal_keeps_the_cursor_plane() {
        for needs_modeset in [false, true] {
            for can_switch in [false, true] {
                for has_cursor in [false, true] {
                    let mut state = CursorState::Active(None);
                    let mut cursor = has_cursor.then_some(&mut state);
                    assert_eq!(
                        commit_recovery(
                            io::ErrorKind::PermissionDenied,
                            needs_modeset,
                            can_switch,
                            cursor.as_deref_mut()
                        ),
                        CommitRecovery::WaitForSession
                    );
                    assert!(cursor.as_ref().is_none_or(|state| state.active()));
                    let action = commit_recovery(io::ErrorKind::InvalidInput, needs_modeset, can_switch, cursor);
                    if needs_modeset && (can_switch || !has_cursor) {
                        assert_eq!(action, CommitRecovery::RecoverMode);
                        assert!(state.active());
                    } else if has_cursor {
                        assert_eq!(action, CommitRecovery::DrawCursor);
                        assert!(matches!(state, CursorState::Disabling));
                    } else {
                        assert_eq!(action, CommitRecovery::RetryFrame);
                    }
                }
            }
        }
    }

    #[test]
    fn software_cursor_fallback_keeps_the_plane_until_the_disable_flips() {
        let image = Rc::new(CursorImage {
            image: crate::image::Image::new(2, 2),
            hotspot: (0, 0),
        });
        for shown in [None, Some((image, (12, 8)))] {
            let mut cursor = CursorState::Active(shown.clone());
            assert!(cursor.shows(shown.as_ref()));
            let refused = io::ErrorKind::InvalidInput;
            assert_eq!(
                commit_recovery(refused, true, false, Some(&mut cursor)),
                CommitRecovery::DrawCursor
            );
            assert!(!cursor.active());
            assert!(!cursor.shows(None));
            assert_eq!(
                commit_recovery(refused, true, false, Some(&mut cursor)),
                CommitRecovery::RecoverMode
            );
            assert_eq!(
                commit_recovery(refused, false, false, Some(&mut cursor)),
                CommitRecovery::RetryFrame
            );
            assert!(matches!(cursor, CursorState::Disabling));
            cursor.committed(None);
            assert!(matches!(cursor, CursorState::AwaitingDisableFlip));
            cursor.reset();
            assert!(matches!(cursor, CursorState::Disabling));
            assert!(!cursor.shows(None));
            cursor.committed(None);
            assert!(matches!(cursor, CursorState::AwaitingDisableFlip));
        }
    }

    #[test]
    fn a_monitor_shows_its_saved_mode_where_it_offers_it() {
        let modes = [mode(1920, 1080, 60, true), mode(1280, 720, 60, false)];
        assert_eq!(pick_mode(&modes, Some((1280, 720, 60_000)), (0, 0)), Some(modes[1]));
        assert_eq!(pick_mode(&modes, Some((1280, 720, 0)), (0, 0)), Some(modes[1]));
        assert_eq!(pick_mode(&modes, Some((1280, 720, 75_000)), (0, 0)), Some(modes[0]));
        assert_eq!(pick_mode(&modes, Some((800, 600, 0)), (0, 0)), Some(modes[0]));
    }

    #[test]
    fn a_monitor_with_no_saved_mode_shows_the_one_it_prefers_or_else_its_first() {
        let modes = [mode(1280, 720, 60, false), mode(1920, 1080, 60, true)];
        assert_eq!(pick_mode(&modes, None, (0, 0)), Some(modes[1]));
        assert_eq!(pick_mode(&modes[..1], None, (0, 0)), Some(modes[0]));
        assert_eq!(pick_mode(&[], None, (0, 0)), None);
    }

    #[test]
    fn a_compatibility_preference_yields_only_to_the_largest_matching_panel_mode() {
        let small = mode(1920, 1080, 60, false);
        let compatibility = mode(3840, 2160, 60, true);
        let native = mode(6144, 2560, 120, false);
        let modes = [
            small,
            compatibility,
            mode(5120, 2160, 144, false),
            native,
            mode(6144, 2560, 60, false),
            mode(7680, 4320, 240, false),
        ];
        let panel = (1210, 500);
        for mm in [panel, (500, 1210)] {
            assert_eq!(hotplug(None, &modes, None, mm), Hotplug::Light(native));
            for saved in [small, compatibility] {
                assert_eq!(pick_mode(&modes, Some(mode_triple(&saved)), mm), Some(saved));
            }
        }
        assert_eq!(initial_modes(&modes, native), [native, compatibility, small]);
        assert_eq!(initial_modes(&modes, compatibility), [compatibility, small]);
        assert_eq!(initial_modes(&modes, small), [small, compatibility]);
        assert_eq!(pick_mode(&modes[..2], None, panel), Some(compatibility));
        for mm in [(0, 0), (1210, 0), (24, 10), (600, 338)] {
            assert_eq!(pick_mode(&modes, None, mm), Some(compatibility));
        }
    }

    #[test]
    fn a_monitor_not_yet_lit_is_lit_in_its_picked_mode() {
        let modes = [mode(1280, 720, 60, false), mode(1920, 1080, 60, true)];
        assert_eq!(hotplug(None, &modes, None, (0, 0)), Hotplug::Light(modes[1]));
    }

    #[test]
    fn a_lit_monitor_that_offers_the_same_modes_is_left_alone() {
        let modes = [mode(1920, 1080, 60, true), mode(1280, 720, 60, false)];
        assert_eq!(hotplug(Some((&modes, modes[1])), &modes, None, (0, 0)), Hotplug::Keep);
    }

    #[test]
    fn a_lit_monitor_that_offers_other_modes_switches_to_the_one_it_prefers_now() {
        let before = [mode(1852, 1089, 120, true), mode(1280, 960, 60, false)];
        let after = [mode(2304, 1920, 120, true), mode(1280, 960, 60, false)];
        assert_eq!(
            hotplug(Some((&before, before[0])), &after, None, (0, 0)),
            Hotplug::Retake(Some(after[0]))
        );
    }

    #[test]
    fn a_lit_monitor_that_offers_other_modes_keeps_its_saved_mode() {
        let before = [mode(1852, 1089, 120, true), mode(1280, 960, 60, false)];
        let after = [mode(2304, 1920, 120, true), mode(1280, 960, 60, false)];
        assert_eq!(
            hotplug(Some((&before, before[1])), &after, Some((1280, 960, 0)), (0, 0)),
            Hotplug::Retake(None)
        );
    }
}
