//! Copies client pixels into compositor-owned memory.

use std::{
    fs::File,
    io, mem,
    os::{
        fd::{AsFd, OwnedFd},
        unix::fs::FileExt,
    },
};

use rustix::fs::{OFlags, fcntl_getfl};

use crate::dmabuf::{CpuMapping, is_dmabuf};

enum Storage {
    File(File),
    Dmabuf(CpuMapping),
}

/// A shared file or a linear DMA-BUF with a declared byte length.
pub struct BufferFile {
    storage: Storage,
    len: usize,
}

impl BufferFile {
    /// A shared-memory pool backed by a readable regular file.
    pub fn new(fd: OwnedFd, len: usize) -> io::Result<Self> {
        let file = File::from(fd);
        let access = fcntl_getfl(&file)? & (OFlags::ACCMODE | OFlags::PATH);
        if access != OFlags::RDONLY && access != OFlags::RDWR {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the pool needs a readable file",
            ));
        }
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the pool needs a regular file",
            ));
        }
        check_file_size(metadata.len(), len)?;
        Ok(Self {
            storage: Storage::File(file),
            len,
        })
    }

    /// A linear DMA-BUF, or a regular file backing a software test buffer.
    pub fn from_dmabuf(fd: OwnedFd, len: usize) -> io::Result<Self> {
        if !is_dmabuf(fd.as_fd()) {
            return Self::new(fd, len);
        }
        let mapping = CpuMapping::new(fd, len)?;
        Ok(Self {
            storage: Storage::Dmabuf(mapping),
            len,
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Changes the declared length of a pool after the client grows its file.
    pub fn grow(&mut self, len: usize) -> io::Result<()> {
        let Storage::File(file) = &self.storage else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a DMA-BUF has a fixed size",
            ));
        };
        if len < self.len {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a pool only grows"));
        }
        check_file_size(file.metadata()?.len(), len)?;
        self.len = len;
        Ok(())
    }

    fn pixel_end(&self, offset: usize, stride: usize, width: usize, pixel_count: usize) -> io::Result<(usize, usize)> {
        let bad_layout = || io::Error::new(io::ErrorKind::InvalidInput, "pixel rows do not fit the buffer");
        if width == 0 || pixel_count == 0 || !pixel_count.is_multiple_of(width) {
            return Err(bad_layout());
        }
        let rows = pixel_count / width;
        let row_bytes = width.checked_mul(size_of::<u32>()).ok_or_else(bad_layout)?;
        let end = stride
            .checked_mul(rows - 1)
            .and_then(|distance| offset.checked_add(distance))
            .and_then(|last_row| last_row.checked_add(row_bytes))
            .filter(|&end| stride >= row_bytes && end <= self.len)
            .ok_or_else(bad_layout)?;
        Ok((row_bytes, end))
    }

    /// Copies four-byte pixels into tightly packed rows, preserving the byte
    /// order and skipping source padding. An incomplete read leaves a
    /// partial copy in the destination and returns an I/O error.
    pub fn read_pixels(&self, offset: usize, stride: usize, width: usize, pixels: &mut [u32]) -> io::Result<()> {
        let (row_bytes, _) = self.pixel_end(offset, stride, width, pixels.len())?;
        let bytes = pixels_as_bytes_mut(pixels);
        match &self.storage {
            Storage::File(file) => read_rows(offset, stride, row_bytes, bytes, |at, row| {
                file.read_exact_at(row, at as u64)
            }),
            Storage::Dmabuf(mapping) => mapping.with_cpu_read(|mapping| {
                read_rows(offset, stride, row_bytes, bytes, |at, row| mapping.read_at(at, row))
            }),
        }
    }

    /// Copies four-byte pixels inside each `(x, y, width, height)` rectangle of
    /// a `buf_width` by `buf_height` buffer into tightly packed `pixels`,
    /// preserving the byte order and leaving pixels outside the rectangles
    /// untouched. An incomplete read returns an I/O error.
    pub fn read_pixel_rects(
        &self,
        offset: usize,
        stride: usize,
        buf_width: usize,
        buf_height: usize,
        rects: &[(usize, usize, usize, usize)],
        pixels: &mut [u32],
    ) -> io::Result<()> {
        let bad_layout = || io::Error::new(io::ErrorKind::InvalidInput, "pixel rows do not fit the buffer");
        let expected_pixels = buf_width.checked_mul(buf_height).ok_or_else(bad_layout)?;
        if pixels.len() != expected_pixels {
            return Err(bad_layout());
        }
        let (row_bytes, end) = self.pixel_end(offset, stride, buf_width, expected_pixels)?;
        for &(x, y, width, height) in rects {
            if x.checked_add(width).is_none_or(|right| right > buf_width)
                || y.checked_add(height).is_none_or(|bottom| bottom > buf_height)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "damaged rectangle lies outside the buffer",
                ));
            }
        }
        let bytes = pixels_as_bytes_mut(pixels);
        match &self.storage {
            Storage::File(file) => {
                check_file_size(file.metadata()?.len(), end)?;
                read_rect_rows(offset, stride, buf_width, row_bytes, rects, bytes, |at, dst| {
                    file.read_exact_at(dst, at as u64)
                })
            }
            Storage::Dmabuf(mapping) => mapping.with_cpu_read(|mapping| {
                read_rect_rows(offset, stride, buf_width, row_bytes, rects, bytes, |at, dst| {
                    mapping.read_at(at, dst)
                })
            }),
        }
    }

    /// Writes tightly packed four-byte pixels into a shared-memory file at
    /// `offset` with row `stride`, preserving the file's seek position.
    pub fn write_pixels(&self, offset: usize, stride: usize, width: usize, pixels: &[u32]) -> io::Result<()> {
        let (row_bytes, end) = self.pixel_end(offset, stride, width, pixels.len())?;
        let Storage::File(file) = &self.storage else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot write SHM capture pixels into a DMA-BUF",
            ));
        };
        let access = fcntl_getfl(file)? & (OFlags::ACCMODE | OFlags::PATH);
        if access != OFlags::RDWR {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the pool file is not writable",
            ));
        }
        check_file_size(file.metadata()?.len(), end)?;

        // SAFETY: pixels is a valid slice of initialized u32 values.
        let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), mem::size_of_val(pixels)) };
        write_rows(offset, stride, row_bytes, bytes, |at, row| {
            file.write_all_at(row, at as u64)
        })
    }
}

fn pixels_as_bytes_mut(pixels: &mut [u32]) -> &mut [u8] {
    // SAFETY: pixels is an exclusive slice of initialized u32s. Every byte
    // can be written independently because all bit patterns are valid.
    unsafe { std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), mem::size_of_val(pixels)) }
}

fn read_rows(
    offset: usize,
    stride: usize,
    row_bytes: usize,
    destination: &mut [u8],
    mut read: impl FnMut(usize, &mut [u8]) -> io::Result<()>,
) -> io::Result<()> {
    if stride == row_bytes {
        return read(offset, destination);
    }
    for (row, destination) in destination.chunks_exact_mut(row_bytes).enumerate() {
        read(offset + row * stride, destination)?;
    }
    Ok(())
}

fn read_rect_rows(
    offset: usize,
    stride: usize,
    buf_width: usize,
    row_bytes: usize,
    rects: &[(usize, usize, usize, usize)],
    destination: &mut [u8],
    mut read: impl FnMut(usize, &mut [u8]) -> io::Result<()>,
) -> io::Result<()> {
    for &(x, y, width, height) in rects {
        if width == 0 || height == 0 {
            continue;
        }
        if x == 0 && width == buf_width && stride == row_bytes {
            let start = y * row_bytes;
            let len = height * row_bytes;
            read(offset + start, &mut destination[start..start + len])?;
            continue;
        }
        let copy_bytes = width * size_of::<u32>();
        let x_bytes = x * size_of::<u32>();
        for row in y..y + height {
            let dst_start = row * row_bytes + x_bytes;
            let src_start = offset + row * stride + x_bytes;
            read(src_start, &mut destination[dst_start..dst_start + copy_bytes])?;
        }
    }
    Ok(())
}

fn write_rows(
    offset: usize,
    stride: usize,
    row_bytes: usize,
    source: &[u8],
    mut write: impl FnMut(usize, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    if stride == row_bytes {
        return write(offset, source);
    }
    for (row, source) in source.chunks_exact(row_bytes).enumerate() {
        write(offset + row * stride, source)?;
    }
    Ok(())
}

fn check_file_size(file_size: u64, len: usize) -> io::Result<()> {
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "an empty pool"));
    }
    if file_size < len as u64 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the file is shorter than the pool",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memfd(len: u64) -> OwnedFd {
        let fd = rustix::fs::memfd_create("fulcrum-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, len).unwrap();
        fd
    }

    #[test]
    fn a_buffer_reads_its_rows_at_the_given_offset() {
        let fd = memfd(64);
        rustix::io::pwrite(&fd, &12u32.to_le_bytes(), 5).unwrap();
        rustix::io::pwrite(&fd, &34u32.to_le_bytes(), 13).unwrap();
        let buffer = BufferFile::new(fd.try_clone().unwrap(), 64).unwrap();
        let mut pixels = [0; 2];
        buffer.read_pixels(5, 8, 1, &mut pixels).unwrap();
        assert_eq!(pixels.map(u32::from_le), [12, 34]);
        assert_eq!(rustix::fs::seek(&fd, rustix::fs::SeekFrom::Current(0)).unwrap(), 0);
    }

    #[test]
    fn a_pool_only_grows_to_the_size_of_its_file() {
        let fd = memfd(8);
        let mut buffer = BufferFile::new(fd.try_clone().unwrap(), 4).unwrap();
        assert!(buffer.grow(2).is_err());
        assert!(buffer.grow(12).is_err());
        assert_eq!(buffer.len(), 4);

        rustix::fs::ftruncate(fd, 12).unwrap();
        buffer.grow(12).unwrap();
        assert_eq!(buffer.len(), 12);
    }

    #[test]
    fn an_empty_pool_is_refused() {
        assert!(BufferFile::new(memfd(0), 0).is_err());
    }

    #[test]
    fn a_buffer_writes_its_rows_at_the_given_offset() {
        let fd = memfd(64);
        let buffer = BufferFile::new(fd.try_clone().unwrap(), 64).unwrap();
        let src = [0x1122_3344u32.to_le(), 0x5566_7788u32.to_le()];
        buffer.write_pixels(4, 12, 1, &src).unwrap();
        let mut out = [0u32; 2];
        buffer.read_pixels(4, 12, 1, &mut out).unwrap();
        assert_eq!(out, src);
        assert_eq!(rustix::fs::seek(&fd, rustix::fs::SeekFrom::Current(0)).unwrap(), 0);
        rustix::fs::ftruncate(&fd, 4).unwrap();
        assert!(buffer.write_pixels(4, 12, 1, &src).is_err());
    }

    #[test]
    fn rejects_invalid_pixel_layouts() {
        let fd = memfd(64);
        let buffer = BufferFile::new(fd, 64).unwrap();
        let mut pixels = [0u32; 3];
        assert!(buffer.read_pixels(0, 8, 0, &mut pixels).is_err());
        assert!(buffer.read_pixels(0, 8, 2, &mut pixels).is_err());
        assert!(buffer.read_pixels(0, 4, 2, &mut pixels[..2]).is_err());
        assert!(buffer.read_pixels(usize::MAX - 4, 8, 2, &mut pixels[..2]).is_err());
        assert!(buffer.read_pixels(60, 8, 2, &mut pixels[..2]).is_err());
        assert!(buffer.read_pixels(0, 8, 2, &mut []).is_err());
    }

    #[test]
    fn read_pixel_rects_copies_only_the_requested_rectangles() {
        let width = 4usize;
        let height = 4usize;
        let stride = 20usize;
        let offset = 8usize;
        let len = offset + stride * height;
        let fd = memfd(len as u64);
        for y in 0..height {
            for x in 0..width {
                let value = ((y as u32) << 8) | (x as u32) | 0xaa00_0000;
                rustix::io::pwrite(&fd, &value.to_le_bytes(), (offset + y * stride + x * 4) as u64).unwrap();
            }
        }
        let buffer = BufferFile::new(fd.try_clone().unwrap(), len).unwrap();
        let mut pixels = vec![0x1111_1111u32; width * height];
        buffer
            .read_pixel_rects(offset, stride, width, height, &[(1, 1, 2, 2)], &mut pixels)
            .unwrap();
        for y in 0..height {
            for x in 0..width {
                let got = u32::from_le(pixels[y * width + x]);
                if (1..3).contains(&x) && (1..3).contains(&y) {
                    assert_eq!(got, ((y as u32) << 8) | (x as u32) | 0xaa00_0000);
                } else {
                    assert_eq!(got, 0x1111_1111);
                }
            }
        }
        assert!(
            buffer
                .read_pixel_rects(offset, stride, width, height, &[(3, 0, 2, 1)], &mut pixels)
                .is_err()
        );
        rustix::fs::ftruncate(&fd, (offset + stride * 2) as u64).unwrap();
        assert!(
            buffer
                .read_pixel_rects(offset, stride, width, height, &[(0, 2, 2, 1)], &mut pixels)
                .is_err()
        );
        assert!(
            buffer
                .read_pixel_rects(offset, stride, width, height, &[(0, 0, 1, 1)], &mut pixels)
                .is_err()
        );
    }

    #[test]
    fn read_pixel_rects_fast_path_copies_packed_full_width_band() {
        let width = 8usize;
        let height = 10usize;
        let stride = width * 4;
        let offset = 16usize;
        let len = offset + stride * height;
        let fd = memfd(len as u64);
        for y in 0..height {
            for x in 0..width {
                let value = ((y as u32) << 8) | (x as u32) | 0xbb00_0000;
                rustix::io::pwrite(&fd, &value.to_le_bytes(), (offset + y * stride + x * 4) as u64).unwrap();
            }
        }
        let buffer = BufferFile::new(fd, len).unwrap();
        let mut pixels = vec![0x2222_2222u32; width * height];
        buffer
            .read_pixel_rects(offset, stride, width, height, &[(0, 3, width, 2)], &mut pixels)
            .unwrap();
        for y in 0..height {
            for x in 0..width {
                let got = u32::from_le(pixels[y * width + x]);
                if (3..5).contains(&y) {
                    assert_eq!(got, ((y as u32) << 8) | (x as u32) | 0xbb00_0000);
                } else {
                    assert_eq!(got, 0x2222_2222);
                }
            }
        }
    }
}
