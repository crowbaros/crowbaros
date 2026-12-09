//! The standard virtual keyboard and virtual pointer on a thread's Wayland
//! socket (#541, ADR 0046, ADR 0047, ADR 0059).
//!
//! `zwp_virtual_keyboard_manager_v1` and `zwlr_virtual_pointer_manager_v1`
//! are offered on a thread's socket alone (`policy.rs`). Their events drive
//! that thread's Agent's pointer through the same ops Lever's
//! `crowbar_agent_ops_v1` uses (`agent_input/ops.rs`), so every rule that holds
//! an op holds them: the use share, one thread to a window, the Agent's own
//! clipboard, the pace, the hold when the person steps in, the lock, and the
//! stop. These protocols cannot refuse aloud, so a refused event is dropped
//! and touches no window.
//!
//! - **Where keys go.** A thread's virtual keyboards type into the window
//!   that has the thread's Agent's keyboard: the one `give_keyboard`, a wlr
//!   toplevel handle's `activate`, or a virtual pointer's press gave it.
//!   Each key is read in the keymap the virtual keyboard gave, which
//!   libxkbcommon compiles and writes again before the app is sent it. The
//!   person's keymap goes back to the app when the person's keyboard does.
//! - **Where the pointer goes.** A virtual pointer made with an output maps
//!   its absolute motion onto that output, and its events go to the window
//!   under it on the workspace showing there. One made with no output moves
//!   within the window that has the thread's Agent's keyboard, at that
//!   window's size, wherever the window is.
//! - **One queue for each thread.** A thread's events run in the order they
//!   came, one op at a time: a glide finishes before the click after it, and
//!   in a window on screen keys are spaced at the `text` op's rate.

use crate::{agent_input::VIRTUAL_KEY_PACE, model::ids::VirtualDeviceId};

pub(crate) const VIRTUAL_KEYBOARD_MANAGER_VERSION: u32 = 1;
pub(crate) const VIRTUAL_POINTER_MANAGER_VERSION: u32 = 2;

/// The most events one thread's queue holds. Past it, events are dropped.
pub const MAX_QUEUED_VIRTUAL_EVENTS: usize = 512;
/// The largest keymap a virtual keyboard may give.
const MAX_KEYMAP_BYTES: u64 = 1 << 20;
/// Wheel motion in one step of the scroll op, as `wl_pointer.axis` gives it.
const AXIS_STEP: f64 = 15.0;
/// `KEY_MAX` from `linux/input-event-codes.h`: no key has a code above it.
const KEY_MAX: u32 = 0x2ff;
/// The pointer buttons a virtual pointer may press: `BTN_LEFT` to `BTN_TASK`.
const BUTTONS: std::ops::RangeInclusive<u32> = 0x110..=0x117;

/// What running one event did.
enum Ran {
    /// It finished, and the next may run after this long.
    Done(Option<std::time::Duration>),
    /// Its op is in flight, and answers through `finish_agent_op`.
    InFlight,
}

mod protocol;
mod queue;

/// `TMPFS_MAGIC` and `HUGETLBFS_MAGIC` from `linux/magic.h`: the file
/// systems of a memfd and of `XDG_RUNTIME_DIR`, which live in memory.
const MEMORY_FILE_SYSTEMS: [u64; 2] = [0x0102_1994, 0x9584_58f6];

/// Reads a keymap a virtual keyboard handed over. Only a regular file in
/// memory is read, a memfd or one in `XDG_RUNTIME_DIR`, so neither a pipe
/// nor a file on a slow or user-served file system can keep Fulcrum
/// waiting, and never more than [`MAX_KEYMAP_BYTES`].
fn read_keymap(fd: &std::os::fd::OwnedFd, size: u32) -> Result<Vec<u8>, String> {
    use rustix::fs::{FileType, fstat, fstatfs};
    let stat = fstat(fd).map_err(|e| format!("fstat: {e}"))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err("the keymap is not in a regular file".into());
    }
    let fs = fstatfs(fd).map_err(|e| format!("fstatfs: {e}"))?;
    if !MEMORY_FILE_SYSTEMS.contains(&(fs.f_type as u64)) {
        return Err("the keymap is not in a file in memory".into());
    }
    let size = u64::from(size);
    if size == 0 || size > MAX_KEYMAP_BYTES {
        return Err(format!("a keymap of {size} bytes"));
    }
    if (stat.st_size as u64) < size {
        return Err("the keymap's file is shorter than its size".into());
    }
    let mut text = vec![0u8; size as usize];
    let mut read = 0;
    while read < text.len() {
        match rustix::io::pread(fd, &mut text[read..], read as u64) {
            Ok(0) => return Err("the keymap's file ended early".into()),
            Ok(count) => read += count,
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("read: {error}")),
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::{queue::clamp_into, *};

    #[test]
    fn clamp_keeps_a_point_inside_its_rectangle() {
        assert_eq!(clamp_into(-5.0, 0, 100), 0.0);
        assert_eq!(clamp_into(150.0, 0, 100), 99.0);
        assert_eq!(clamp_into(1950.0, 1920, 1280), 1950.0);
        assert_eq!(clamp_into(5000.0, 1920, 1280), 3199.0);
    }

    #[test]
    fn a_keymap_is_read_only_from_a_regular_file_of_its_size() {
        use rustix::fs::{MemfdFlags, memfd_create};
        let file = memfd_create("keymap", MemfdFlags::CLOEXEC).unwrap();
        rustix::io::write(&file, b"xkb_keymap {};\0").unwrap();
        assert_eq!(read_keymap(&file, 15).unwrap(), b"xkb_keymap {};\0");
        assert!(read_keymap(&file, 4096).is_err(), "longer than the file");
        assert!(read_keymap(&file, 0).is_err());
        let (reader, _writer) = rustix::pipe::pipe().unwrap();
        assert!(read_keymap(&reader, 15).is_err(), "a pipe could keep Fulcrum waiting");
        let on_disk = std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        let on_disk = std::os::fd::OwnedFd::from(on_disk);
        let fs = rustix::fs::fstatfs(&on_disk).unwrap();
        if !MEMORY_FILE_SYSTEMS.contains(&(fs.f_type as u64)) {
            assert!(
                read_keymap(&on_disk, 15).is_err(),
                "a file on disk could keep Fulcrum waiting"
            );
        }
    }
}
