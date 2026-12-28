use std::{io, os::fd::BorrowedFd};

use fulcrum_sys::drm::{Connector, Device, DumbBuffer, FORMAT_XRGB8888, ModeInfo};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::drm::{Scanout, dumb_pair, modeset};
use crate::{image::Image, log};

pub(super) struct Snapshot {
    pub(super) damage: crate::model::damage::DamageTracker,
    pub(super) image: Image,
    pub(super) source: (i32, i32),
}

pub(super) struct Mirrors {
    device: Device,
    sinks: Vec<Sink>,
}

struct Sink {
    connector: Connector,
    scanout: Scanout,
    buffers: Option<[DumbBuffer; 2]>,
    flip: Flip,
}

#[derive(Default)]
struct Flip {
    front: usize,
    pending: Option<u64>,
    shown: Option<u64>,
}

impl Flip {
    fn back(&self, serial: u64) -> Option<usize> {
        (self.pending.is_none() && !self.shown(serial)).then_some(1 - self.front)
    }

    fn finish(&mut self) {
        if let Some(serial) = self.pending.take() {
            self.front = 1 - self.front;
            self.shown = Some(serial);
        }
    }

    fn shown(&self, serial: u64) -> bool {
        self.shown.is_some_and(|shown| shown >= serial)
    }
}

impl Mirrors {
    pub(super) fn new(device: Device) -> Self {
        Self {
            device,
            sinks: Vec::new(),
        }
    }

    pub(super) fn fd(&self) -> BorrowedFd<'_> {
        self.device.fd()
    }

    pub(super) fn connected(&self) -> bool {
        !self.sinks.is_empty()
    }

    pub(super) fn modes(&self) -> Vec<(i32, i32)> {
        self.sinks.iter().filter_map(Sink::size).collect()
    }

    pub(super) fn ready(&self) -> bool {
        self.sinks.iter().any(|sink| sink.flip.pending.is_none())
    }

    pub(super) fn shown(&self, serial: u64) -> bool {
        self.sinks.iter().all(|sink| sink.flip.shown(serial))
    }

    pub(super) fn flips(&mut self) -> io::Result<()> {
        let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
        let fd = self.device.fd();
        let mut events = [PollFd::new(&fd, PollFlags::IN)];
        if poll(&mut events, Some(&zero))? == 0 {
            return Ok(());
        }
        if !events[0].revents().contains(PollFlags::IN) {
            return Err(io::Error::other("mirror card is unavailable"));
        }
        for event in self.device.read_flips()? {
            if let Some(sink) = self.sinks.iter_mut().find(|sink| sink.scanout.crtc == event.crtc) {
                sink.flip.finish();
            }
        }
        Ok(())
    }

    pub(super) fn pause(&mut self) {
        self.blank();
    }

    pub(super) fn blank(&mut self) {
        for mut sink in self.sinks.drain(..) {
            sink.release(&self.device);
        }
    }

    pub(super) fn scan(&mut self) {
        if let Err(error) = self.rescan() {
            log::warning!("could not scan mirror card: {error}");
            self.blank();
        }
    }

    fn rescan(&mut self) -> io::Result<()> {
        let (crtcs, connectors) = self.device.resources()?;
        let planes = self.device.planes()?;
        let connected: Vec<_> = connectors
            .into_iter()
            .filter_map(|id| match self.device.connector(id) {
                Ok(connector) => (connector.connected && !connector.modes.is_empty()).then_some(connector),
                Err(error) => {
                    log::warning!("could not read mirror connector {id}: {error}");
                    None
                }
            })
            .collect();
        self.sinks.retain_mut(|sink| {
            if connected
                .iter()
                .any(|connector| connector.id == sink.connector.id && connector.modes == sink.connector.modes)
            {
                return true;
            }
            log::info!("mirror disconnected name={}", sink.connector.name());
            sink.release(&self.device);
            false
        });
        self.flips()?;
        for connector in connected {
            if self.sinks.iter().any(|sink| connector.id == sink.connector.id) {
                continue;
            }
            match Scanout::find(
                &self.device,
                &connector,
                &crtcs,
                &planes,
                self.sinks.iter().map(|sink| &sink.scanout),
            ) {
                Ok((_, scanout)) => self.sinks.push(Sink {
                    connector,
                    scanout,
                    buffers: None,
                    flip: Flip::default(),
                }),
                Err(error) => log::warning!("could not set up mirror {}: {error}", connector.name()),
            }
        }
        Ok(())
    }

    pub(super) fn present(&mut self, image: &Snapshot, serial: u64) {
        self.sinks.retain_mut(|sink| {
            let Some(back) = sink.flip.back(serial) else {
                return true;
            };
            match sink.commit(&self.device, image, back) {
                Ok(()) => {
                    sink.flip.pending = Some(serial);
                    true
                }
                Err(error) => {
                    log::warning!("could not show mirror {}: {error}", sink.connector.name());
                    sink.release(&self.device);
                    false
                }
            }
        });
    }
}

impl Drop for Mirrors {
    fn drop(&mut self) {
        self.blank();
    }
}

impl Sink {
    fn size(&self) -> Option<(i32, i32)> {
        if let Some([buffer, _]) = &self.buffers {
            return Some((buffer.width as i32, buffer.height as i32));
        }
        modes_in_order(&self.connector.modes)
            .next()
            .map(|mode| (i32::from(mode.hdisplay), i32::from(mode.vdisplay)))
    }

    fn release(&mut self, device: &Device) {
        if let Some(buffers) = self.buffers.take() {
            if let Err(error) = retry_busy(|| device.disable(&self.scanout.disable_changes())) {
                log::warning!("could not turn off mirror {}: {error}", self.connector.name());
            }
            for buffer in buffers {
                device.destroy(buffer);
            }
        }
    }

    fn commit(&mut self, device: &Device, image: &Snapshot, back: usize) -> io::Result<()> {
        let scanout = &self.scanout;
        if let Some(buffers) = &mut self.buffers {
            let buffer = &mut buffers[back];
            let change = write(scanout, buffer, image);
            return retry_busy(|| device.commit(&[change], false, false));
        }
        let (mode, buffers) = try_modes(&self.connector.modes, |mode| light(device, scanout, mode, image, back))?;
        log::info!(
            "mirror connected name={} size={}x{} refresh={}",
            self.connector.name(),
            mode.hdisplay,
            mode.vdisplay,
            mode.refresh_millihertz()
        );
        self.buffers = Some(buffers);
        Ok(())
    }
}

fn modes_in_order(modes: &[ModeInfo]) -> impl Iterator<Item = ModeInfo> {
    modes
        .iter()
        .filter(|mode| mode.preferred())
        .chain(modes.iter().filter(|mode| !mode.preferred()))
        .copied()
}

fn try_modes<T>(modes: &[ModeInfo], mut attempt: impl FnMut(ModeInfo) -> io::Result<T>) -> io::Result<(ModeInfo, T)> {
    let mut failure = io::Error::other("no usable mode");
    for mode in modes_in_order(modes) {
        match retry_busy(|| attempt(mode)) {
            Ok(result) => return Ok((mode, result)),
            Err(error) if busy(&error) || error.kind() == io::ErrorKind::PermissionDenied => return Err(error),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

fn busy(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ResourceBusy | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn retry_busy<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for delay in [4, 8, 16, 32] {
        match attempt() {
            Err(error) if busy(&error) => std::thread::sleep(std::time::Duration::from_millis(delay)),
            result => return result,
        }
    }
    attempt()
}

fn coverage(index: i32, source: i32, target: i32) -> impl Iterator<Item = (usize, u64)> + Clone {
    let unit = target as u64;
    let start = index as u64 * source as u64;
    let end = start + source as u64;
    (start / unit..end.div_ceil(unit)).map(move |pixel| {
        let overlap = end.min((pixel + 1) * unit) - start.max(pixel * unit);
        (pixel as usize, overlap)
    })
}

fn reduce(image: &Image, area: crate::geometry::Rect, line: &mut [u32], mut write_row: impl FnMut(u32, &[u32])) {
    let (width, height) = (area.width, area.height);
    if image.width == 2 * width && image.height == 2 * height {
        let stride = image.width as usize;
        for (y, pair) in image.pixels.chunks_exact(2 * stride).enumerate() {
            let (top, bottom) = pair.split_at(stride);
            let blocks = top.as_chunks::<2>().0.iter().zip(bottom.as_chunks::<2>().0);
            for (pixel, (a, b)) in line[area.x as usize..].iter_mut().zip(blocks) {
                let mut sum = [2_u16; 4];
                for sample in [a[0], a[1], b[0], b[1]] {
                    for (total, channel) in sum.iter_mut().zip(sample.to_ne_bytes()) {
                        *total += u16::from(channel);
                    }
                }
                *pixel = u32::from_ne_bytes(sum.map(|value| (value / 4) as u8));
            }
            write_row(y as u32 + area.y as u32, line);
        }
        return;
    }
    let columns: Vec<_> = (0..width).map(|x| coverage(x, image.width, width)).collect();
    let weight = image.width as u64 * image.height as u64;
    for y in 0..height {
        let rows = coverage(y, image.height, height);
        for (pixel, column) in line[area.x as usize..].iter_mut().zip(&columns) {
            let mut sum = [weight / 2; 4];
            for (row, dy) in rows.clone() {
                let start = row * image.width as usize;
                for (x, dx) in column.clone() {
                    let rgba = image.pixels[start + x].to_ne_bytes();
                    for (total, channel) in sum.iter_mut().zip(rgba) {
                        *total += u64::from(channel) * dx * dy;
                    }
                }
            }
            *pixel = u32::from_ne_bytes(sum.map(|value| (value / weight) as u8));
        }
        write_row((y + area.y) as u32, line);
    }
}

fn write_rows(snapshot: &Snapshot, size: (i32, i32), mut write_row: impl FnMut(u32, &[u32])) {
    let area = crate::model::scene::fit(snapshot.source, size);
    let image = &snapshot.image;
    let mut line = vec![0; size.0 as usize];
    for y in (0..area.y).chain(area.y + area.height..size.1) {
        write_row(y as u32, &line);
    }
    if area.width < image.width || area.height < image.height {
        reduce(image, area, &mut line, write_row);
        return;
    }
    let columns: Vec<_> = if area.width == image.width {
        Vec::new()
    } else {
        (0..area.width)
            .map(|x| (i64::from(x) * i64::from(image.width) / i64::from(area.width)) as usize)
            .collect()
    };
    for y in 0..area.height {
        let row = (i64::from(y) * i64::from(image.height) / i64::from(area.height)) as usize;
        let start = row * image.width as usize;
        let source = &image.pixels[start..start + image.width as usize];
        let at = (y + area.y) as u32;
        if columns.is_empty() && area.width == size.0 {
            write_row(at, source);
            continue;
        }
        let target = &mut line[area.x as usize..(area.x + area.width) as usize];
        if columns.is_empty() {
            target.copy_from_slice(source);
        } else {
            for (pixel, &column) in target.iter_mut().zip(&columns) {
                *pixel = source[column];
            }
        }
        write_row(at, &line);
    }
}

fn write(scanout: &Scanout, buffer: &mut DumbBuffer, image: &Snapshot) -> fulcrum_sys::drm::Change {
    write_rows(image, (buffer.width as i32, buffer.height as i32), |row, pixels| {
        buffer.write_row(row, pixels);
    });
    (scanout.plane, scanout.props.plane_fb, u64::from(buffer.framebuffer))
}

fn light(
    device: &Device,
    scanout: &Scanout,
    mode: ModeInfo,
    image: &Snapshot,
    back: usize,
) -> io::Result<[DumbBuffer; 2]> {
    let size = (u32::from(mode.hdisplay), u32::from(mode.vdisplay));
    let mut buffers = dumb_pair(device, size.0, size.1, FORMAT_XRGB8888)?;
    let result = device.mode_blob(&mode).and_then(|blob| {
        let mut changes = modeset(scanout, size, blob).to_vec();
        changes.push(write(scanout, &mut buffers[back], image));
        let result = device.commit(&changes, true, false);
        device.destroy_blob(blob);
        result
    });
    if let Err(error) = result {
        for buffer in buffers {
            device.destroy(buffer);
        }
        return Err(error);
    }
    Ok(buffers)
}

#[cfg(test)]
mod tests {
    use super::{Flip, Image, ModeInfo, Snapshot, io, try_modes, write_rows};

    fn scale(snapshot: &Snapshot, size: (i32, i32)) -> Image {
        let mut frame = Image::new(size.0, size.1);
        frame.pixels.fill(u32::MAX);
        write_rows(snapshot, size, |y, pixels| {
            let start = y as usize * size.0 as usize;
            frame.pixels[start..start + size.0 as usize].copy_from_slice(pixels);
        });
        frame
    }

    #[test]
    fn a_full_width_copy_writes_the_image_rows_directly_and_replaces_both_bars() {
        let snapshot = Snapshot {
            damage: Default::default(),
            image: Image {
                width: 3,
                height: 2,
                pixels: vec![1, 2, 3, 4, 5, 6],
            },
            source: (6, 4),
        };
        let mut seen = [false; 5];
        write_rows(&snapshot, (3, 5), |row, pixels| {
            let row = row as usize;
            assert!(!seen[row]);
            seen[row] = true;
            if (1..3).contains(&row) {
                assert!(std::ptr::eq(pixels, &snapshot.image.pixels[(row - 1) * 3..row * 3]));
            } else {
                assert_eq!(pixels, [0; 3]);
            }
        });
        assert_eq!(seen, [true; 5]);
        let wide = scale(&snapshot, (6, 2));
        assert_eq!(wide.pixels, [0, 1, 2, 3, 0, 0, 0, 4, 5, 6, 0, 0]);
    }

    #[test]
    fn a_smaller_mirror_keeps_one_pixel_strokes_in_both_directions() {
        for edge in [2, 3] {
            for vertical in [false, true] {
                for position in 0..4 {
                    let mut image = Image::new(4, 4);
                    for offset in 0..4 {
                        let index = if vertical {
                            offset * 4 + position
                        } else {
                            position * 4 + offset
                        };
                        image.pixels[index] = 0xffff_ffff;
                    }
                    let frame = scale(
                        &Snapshot {
                            image,
                            source: (4, 4),
                            damage: Default::default(),
                        },
                        (edge, edge),
                    );
                    if edge == 2 {
                        assert_eq!(frame.pixels.iter().filter(|&&p| p == 0x8080_8080).count(), 2);
                    }
                    assert!(
                        frame.pixels.iter().any(|p| *p & 0xff != 0),
                        "{edge}, {vertical}, {position}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_mirror_samples_the_shared_image_inside_its_own_fit() {
        let snapshot = Snapshot {
            damage: Default::default(),
            image: Image {
                width: 7,
                height: 4,
                pixels: (1..=28).collect(),
            },
            source: (12, 7),
        };
        for width in 1..=15 {
            for height in 1..=15 {
                let size = (width, height);
                let area = crate::model::scene::fit(snapshot.source, size);
                let mut fitted = snapshot.image.resized(area.width, area.height).into_owned();
                if area.width < 7 || area.height < 4 {
                    let grid = snapshot.image.resized(area.width * 7, area.height * 4);
                    for y in 0..area.height {
                        for x in 0..area.width {
                            let mut sum = 0;
                            for dy in 0..4 {
                                for dx in 0..7 {
                                    sum += grid.pixel(x * 7 + dx, y * 4 + dy).unwrap();
                                }
                            }
                            fitted.pixels[(y * area.width + x) as usize] = (sum + 14) / 28;
                        }
                    }
                }
                let frame = scale(&snapshot, size);
                for y in 0..height {
                    for x in 0..width {
                        let expected = fitted.pixel(x - area.x, y - area.y).unwrap_or(0);
                        assert_eq!(frame.pixel(x, y), Some(expected));
                    }
                }
            }
        }
    }

    #[test]
    fn a_transient_setup_error_retries_the_preferred_mode_and_a_bad_mode_falls_back() {
        let modes = [
            ModeInfo::default(),
            ModeInfo {
                kind: 1 << 3,
                ..ModeInfo::default()
            },
        ];
        for kind in [
            io::ErrorKind::ResourceBusy,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::Interrupted,
            io::ErrorKind::InvalidInput,
        ] {
            let mut attempted = Vec::new();
            let (selected, ()) = try_modes(&modes, |mode| {
                attempted.push(mode);
                if attempted.len() == 1 {
                    Err(io::Error::from(kind))
                } else {
                    Ok(())
                }
            })
            .unwrap();
            let expected = if kind == io::ErrorKind::InvalidInput {
                modes[0]
            } else {
                modes[1]
            };
            assert_eq!(attempted, [modes[1], expected]);
            assert_eq!(selected, expected);
        }
    }

    #[test]
    fn a_card_wide_refusal_does_not_restart_the_retry_budget_for_each_mode() {
        let modes = [ModeInfo::default(); 20];
        for (kind, limit) in [(io::ErrorKind::ResourceBusy, 5), (io::ErrorKind::PermissionDenied, 1)] {
            let mut attempts = 0;
            let result = try_modes(&modes, |_| {
                attempts += 1;
                Err::<(), _>(io::Error::from(kind))
            });
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(attempts, limit);
        }
    }

    #[test]
    fn the_mirror_fills_the_fit_and_leaves_the_bars_black() {
        let image = Image {
            width: 2,
            height: 1,
            pixels: vec![1, 2],
        };
        let wide = scale(
            &Snapshot {
                damage: Default::default(),
                image: image.clone(),
                source: (2, 1),
            },
            (4, 4),
        );
        assert_eq!(wide.pixels, [0, 0, 0, 0, 1, 1, 2, 2, 1, 1, 2, 2, 0, 0, 0, 0]);
        let tall = scale(
            &Snapshot {
                damage: Default::default(),
                image: Image {
                    width: 1,
                    height: 2,
                    pixels: image.pixels,
                },
                source: (1, 2),
            },
            (4, 2),
        );
        assert_eq!(tall.pixels, [0, 1, 0, 0, 0, 2, 0, 0]);
    }

    #[test]
    fn rounding_the_intermediate_image_does_not_move_the_bars() {
        let sample = Snapshot {
            damage: Default::default(),
            image: Image {
                width: 3,
                height: 2,
                pixels: vec![1; 6],
            },
            source: (5, 3),
        };
        let frame = scale(&sample, (10, 10));
        assert_eq!(frame.pixels.iter().filter(|pixel| **pixel != 0).count(), 60);
        assert_eq!(frame.pixel(0, 1), Some(0));
        assert_eq!(frame.pixel(0, 2), Some(1));
    }

    #[test]
    fn each_mirror_waits_only_for_its_own_flip_and_skips_superseded_frames() {
        let mut fast = Flip::default();
        let mut slow = Flip::default();
        for flip in [&mut fast, &mut slow] {
            assert_eq!(flip.back(0), Some(1));
            flip.pending = Some(0);
        }
        fast.finish();
        assert_eq!(fast.back(0), None);
        assert_eq!(fast.back(1), Some(0));
        fast.pending = Some(1);
        assert!(!fast.shown(1));
        fast.finish();
        assert!(fast.shown(1));
        assert!(!slow.shown(0));
        assert_eq!(slow.back(2), None);
        slow.finish();
        assert_eq!(slow.back(2), Some(0));
        slow.pending = Some(2);
        slow.finish();
        assert!(slow.shown(1));
        assert_eq!(slow.back(1), None);
        assert_eq!(slow.back(3), Some(1));
    }
}
