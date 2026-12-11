//! Telling a dma-buf from other files, and reading one with the CPU.
//!
//! The CPU fallback maps real dma-bufs and brackets pixel copies with
//! `DMA_BUF_IOCTL_SYNC`. Regular files used by the software backend are read
//! separately with positioned file I/O (see `shm.rs`).
//!
//! Only a dma-buf goes to the GPU's import. A software renderer imports a
//! memfd by mapping it, so a client that shrank one could crash the
//! compositor. A dma-buf has a fixed size for the lifetime of its descriptor.

use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    ptr::{self, NonNull},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{SeekFrom, seek},
    ioctl::{Setter, Updater, ioctl, opcode},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};

pub(crate) struct CpuMapping {
    fd: OwnedFd,
    start: NonNull<u8>,
    len: usize,
}

// SAFETY: this value exclusively owns the mapping, and no reference into it
// escapes. Moving the owner transfers responsibility for unmapping it.
unsafe impl Send for CpuMapping {}

impl CpuMapping {
    pub(crate) fn new(fd: OwnedFd, len: usize) -> io::Result<Self> {
        if !is_dmabuf(fd.as_fd()) || len == 0 || len > isize::MAX as usize || seek(&fd, SeekFrom::End(0))? < len as u64
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid DMA-BUF mapping"));
        }
        // SAFETY: the kernel chooses the address of a new read-only mapping
        // within the fixed bounds of a verified DMA-BUF.
        let start = unsafe { mmap(ptr::null_mut(), len, ProtFlags::READ, MapFlags::SHARED, &fd, 0)? };
        let Some(start) = NonNull::new(start.cast::<u8>()) else {
            // SAFETY: mmap succeeded at this address with this length.
            let _ = unsafe { munmap(start, len) };
            return Err(io::Error::other("mmap returned null"));
        };
        Ok(Self { fd, start, len })
    }

    pub(crate) fn with_cpu_read(&self, copy: impl FnOnce(&Self) -> io::Result<()>) -> io::Result<()> {
        sync(self.fd.as_fd(), SYNC_START | SYNC_READ)?;
        let result = copy(self);
        let finished = sync(self.fd.as_fd(), SYNC_END | SYNC_READ);
        result.and(finished)
    }

    pub(crate) fn read_at(&self, offset: usize, bytes: &mut [u8]) -> io::Result<()> {
        if offset.checked_add(bytes.len()).is_none_or(|end| end > self.len) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "pixel rows exceed the DMA-BUF",
            ));
        }
        // SAFETY: the source lies inside this live mapping. The destination
        // belongs to the caller and cannot alias the mapping, which has never
        // been exposed as a Rust reference.
        unsafe { ptr::copy_nonoverlapping(self.start.as_ptr().add(offset), bytes.as_mut_ptr(), bytes.len()) };
        Ok(())
    }
}

impl Drop for CpuMapping {
    fn drop(&mut self) {
        // SAFETY: this value owns the mapping of this address and length.
        let _ = unsafe { munmap(self.start.as_ptr().cast(), self.len) };
    }
}

/// `struct dma_buf_sync`.
#[repr(C)]
struct Sync {
    flags: u64,
}

/// `DMA_BUF_MAGIC`: the file system every dma-buf is on.
const DMA_BUF_MAGIC: i64 = 0x444d_4142;

/// Whether a descriptor is a dma-buf.
pub fn is_dmabuf(fd: BorrowedFd<'_>) -> bool {
    // `f_type` is narrower on some 32-bit targets.
    #[expect(
        clippy::unnecessary_cast,
        reason = "statfs::f_type is narrower than i64 on 32-bit targets"
    )]
    rustix::fs::fstatfs(fd).is_ok_and(|stat| stat.f_type as i64 == DMA_BUF_MAGIC)
}

const SYNC_READ: u64 = 1;
const SYNC_START: u64 = 0;
const SYNC_END: u64 = 4;

#[repr(C)]
struct ExportSyncFile {
    flags: u32,
    fd: i32,
}

#[repr(C)]
struct SyncMergeData {
    name: [u8; 32],
    fd2: i32,
    fence: i32,
    flags: u32,
    pad: u32,
}

/// Exports a `sync_file` waiting on any pending writes to a dma-buf
/// (`DMA_BUF_IOCTL_EXPORT_SYNC_FILE` with `DMA_BUF_SYNC_READ`).
pub fn export_read_sync_file(fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    if !is_dmabuf(fd) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a DMA-BUF"));
    }
    let mut export = ExportSyncFile {
        flags: SYNC_READ as u32,
        fd: -1,
    };
    loop {
        // SAFETY: `fd` is verified to be a DMA-BUF, and the opcode is
        // `_IOWR('b', 2, struct dma_buf_export_sync_file)`, which reads `flags`
        // and writes the new sync_file descriptor into `export.fd`.
        let result = unsafe {
            ioctl(
                fd,
                Updater::<{ opcode::read_write::<ExportSyncFile>(b'b', 2) }, _>::new(&mut export),
            )
        };
        match result {
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
            Ok(()) => break,
        }
    }
    if export.fd < 0 {
        return Err(io::Error::other("DMA_BUF_IOCTL_EXPORT_SYNC_FILE returned invalid fd"));
    }
    // SAFETY: the kernel created a new sync_file descriptor owned by this caller.
    let sync_fd = unsafe { OwnedFd::from_raw_fd(export.fd) };
    let _ = rustix::io::fcntl_setfd(&sync_fd, rustix::io::FdFlags::CLOEXEC);
    Ok(sync_fd)
}

/// Merges two `sync_file` descriptors into one (`SYNC_IOC_MERGE`) that
/// signals once both inputs have signalled.
pub fn merge_sync_files(first: BorrowedFd<'_>, second: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    let mut name = [0u8; 32];
    name[..7].copy_from_slice(b"fulcrum");
    let mut merge = SyncMergeData {
        name,
        fd2: second.as_raw_fd(),
        fence: -1,
        flags: 0,
        pad: 0,
    };
    loop {
        // SAFETY: the opcode is `_IOWR('>', 3, struct sync_merge_data)`,
        // both input fds stay live through the call, and the kernel writes the
        // merged sync_file descriptor into `merge.fence`.
        let result = unsafe {
            ioctl(
                first,
                Updater::<{ opcode::read_write::<SyncMergeData>(b'>', 3) }, _>::new(&mut merge),
            )
        };
        match result {
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
            Ok(()) => break,
        }
    }
    if merge.fence < 0 {
        return Err(io::Error::other("SYNC_IOC_MERGE returned invalid fd"));
    }
    // SAFETY: the kernel created a new merged sync_file descriptor owned by this caller.
    let merged = unsafe { OwnedFd::from_raw_fd(merge.fence) };
    let _ = rustix::io::fcntl_setfd(&merged, rustix::io::FdFlags::CLOEXEC);
    Ok(merged)
}

/// Returns whether a `sync_file` (or eventfd) is already signalled without blocking.
pub fn sync_file_ready(fd: BorrowedFd<'_>) -> bool {
    let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
    loop {
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, Some(&zero)) {
            Ok(ready) if ready > 0 => {
                return fds[0]
                    .revents()
                    .intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP);
            }
            Ok(_) => return false,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

/// Blocks until a `sync_file` (or eventfd) signals.
pub fn wait_sync_file(fd: BorrowedFd<'_>) -> io::Result<()> {
    loop {
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, None) {
            Ok(ready) if ready > 0 => return Ok(()),
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn sync(fd: BorrowedFd<'_>, flags: u64) -> io::Result<()> {
    loop {
        // SAFETY: the opcode is `_IOW('b', 0, struct dma_buf_sync)`, which the
        // kernel only reads.
        let result = unsafe { ioctl(fd, Setter::<{ opcode::write::<Sync>(b'b', 0) }, _>::new(Sync { flags })) };
        match result {
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => {}
            result => return Ok(result?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memfd_is_not_a_dma_buf() {
        let fd = rustix::fs::memfd_create("not-a-dmabuf", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        assert!(!is_dmabuf(std::os::fd::AsFd::as_fd(&fd)));
    }

    #[test]
    fn a_linear_buffer_gbm_exports_can_be_read_through_a_cpu_mapping() {
        let Some(node) = std::fs::read_dir("/dev/dri").ok().and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| path.to_string_lossy().contains("renderD"))
        }) else {
            crate::skip::skipped("no render node");
            return;
        };
        let Ok(device) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(node)
            .map_err(drop)
            .and_then(|file| crate::gbm::Device::new(file.into()).map_err(drop))
        else {
            crate::skip::skipped("no GBM on the render node");
            return;
        };
        let format = u32::from_le_bytes(*b"XR24");
        let buffer = device.create_linear_buffer(4, 4, format).unwrap();
        let fd = buffer.export(0).unwrap();
        let mapping = CpuMapping::new(fd, 16).unwrap();
        mapping
            .with_cpu_read(|mapping| mapping.read_at(0, &mut [0; 16]))
            .unwrap();
    }

    #[test]
    fn sync_file_structs_match_kernel_uapi_sizes() {
        assert_eq!(size_of::<ExportSyncFile>(), 8);
        assert_eq!(size_of::<SyncMergeData>(), 48);
    }

    #[test]
    fn export_read_sync_file_rejects_memfd_and_ready_tracks_eventfd() {
        let memfd = rustix::fs::memfd_create("not-a-dmabuf", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        assert!(export_read_sync_file(memfd.as_fd()).is_err());

        let ev = rustix::event::eventfd(
            0,
            rustix::event::EventfdFlags::CLOEXEC | rustix::event::EventfdFlags::NONBLOCK,
        )
        .unwrap();
        assert!(!sync_file_ready(ev.as_fd()));
        rustix::io::write(&ev, &1u64.to_ne_bytes()).unwrap();
        assert!(sync_file_ready(ev.as_fd()));
        wait_sync_file(ev.as_fd()).unwrap();
    }

    #[test]
    fn gbm_dmabuf_exports_and_merges_read_sync_files() {
        let Some(node) = std::fs::read_dir("/dev/dri").ok().and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .find(|path| path.to_string_lossy().contains("renderD"))
        }) else {
            crate::skip::skipped("no render node");
            return;
        };
        let Ok(device) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(node)
            .map_err(drop)
            .and_then(|file| crate::gbm::Device::new(file.into()).map_err(drop))
        else {
            crate::skip::skipped("no GBM on the render node");
            return;
        };
        let format = u32::from_le_bytes(*b"XR24");
        let buffer = device.create_linear_buffer(4, 4, format).unwrap();
        let fd = buffer.export(0).unwrap();
        let first = export_read_sync_file(fd.as_fd()).unwrap();
        let second = export_read_sync_file(fd.as_fd()).unwrap();
        let merged = merge_sync_files(first.as_fd(), second.as_fd()).unwrap();
        wait_sync_file(merged.as_fd()).unwrap();
        assert!(sync_file_ready(merged.as_fd()));
        let flags = rustix::io::fcntl_getfd(&merged).unwrap();
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
    }
}
