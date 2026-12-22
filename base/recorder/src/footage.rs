// SPDX-License-Identifier: MIT
//! A recording's file once its encoder is done: what of it plays, and giving
//! it a name.

use crate::ffmpeg;
use crate::pace::By;
use crowbar_fs::capture::{Draft, Unpublished};
use crowbar_protocol::recorder::{Ending, Saved};
use rustix::fs::fstatvfs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

const HEAD: u64 = 8;
const LONG_HEAD: u64 = 16;

/// The disk recordings are on, and the space on it that is left alone.
#[derive(Clone, Copy)]
pub(crate) struct Disk {
    /// Tells how many bytes the person can still write where a file is.
    pub measure: fn(&File) -> io::Result<u64>,
    /// No recording starts with fewer bytes free.
    pub start: u64,
    /// A recording ends once fewer bytes are free.
    pub stop: u64,
}

impl Disk {
    pub(crate) const PERSONS: Self = Self {
        measure: free_space,
        start: 1 << 30,
        stop: 512 << 20,
    };

    pub(crate) fn free(&self, file: &File) -> io::Result<u64> {
        (self.measure)(file)
    }
}

fn free_space(file: &File) -> io::Result<u64> {
    let disk = fstatvfs(file)?;
    Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
}

/// The end of the last whole fragment in a fragmented MP4 of `len` bytes, or
/// zero when nothing in it plays.
fn playable_len(file: &mut (impl Read + Seek), len: u64) -> io::Result<u64> {
    let (mut at, mut playable) = (0, 0);
    let (mut index, mut fragment) = (false, false);
    while len - at >= HEAD {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; HEAD as usize];
        file.read_exact(&mut head)?;
        let [a, b, c, d, kind @ ..] = head;
        let mut size = u64::from(u32::from_be_bytes([a, b, c, d]));
        let mut least = HEAD;
        if size == 1 && len - at >= LONG_HEAD {
            let mut long = [0; 8];
            file.read_exact(&mut long)?;
            size = u64::from_be_bytes(long);
            least = LONG_HEAD;
        }
        if size < least || size > len - at {
            break;
        }
        at += size;
        match &kind {
            b"moov" => index = true,
            b"moof" => fragment = index,
            b"mdat" if fragment => {
                playable = at;
                fragment = false;
            }
            _ if playable > 0 && !fragment => playable = at,
            _ => {}
        }
    }
    Ok(playable)
}

/// Whether anything in a draft plays yet.
pub(crate) fn plays(draft: &Draft) -> bool {
    let playable = || playable_len(&mut draft.reader()?, draft.file().metadata()?.len());
    playable().is_ok_and(|len| len > 0)
}

/// Cut off what follows the last whole fragment. Returns whether anything
/// plays.
fn trim(draft: &Draft) -> io::Result<bool> {
    let len = draft.file().metadata()?.len();
    let playable = playable_len(&mut draft.reader()?, len)?;
    if playable > 0 && playable < len {
        draft.file().set_len(playable)?;
    }
    Ok(playable > 0)
}

fn rewritten(draft: &Draft, by: By<'_>, disk: Disk) -> io::Result<Draft> {
    let len = draft.file().metadata()?.len();
    if disk.free(draft.file())? < len.saturating_add(disk.stop) {
        return Err(io::Error::other("there is no room for a second copy"));
    }
    let copy = draft.copy()?;
    ffmpeg::rewrite(draft.reader()?, copy.file(), by)?;
    if copy.file().metadata()?.len() == 0 {
        return Err(io::Error::other("FFmpeg wrote nothing"));
    }
    Ok(copy)
}

/// Give a recording its name. With `rewrite_by` it is first copied into a file
/// that seeks everywhere, if the disk has room for both, and it is saved as it
/// is when that fails. `None` means nothing in it plays, and it is removed.
/// After an error the draft is still on the disk, for a later run to save.
pub(crate) fn save(draft: Draft, ending: Ending, rewrite_by: Option<By<'_>>, disk: Disk) -> io::Result<Option<Saved>> {
    match trim(&draft) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) => {
            draft.leave();
            return Err(error);
        }
    }
    let dir = draft.dir().to_owned();
    let copied = rewrite_by.and_then(|by| {
        rewritten(&draft, by, disk)
            .and_then(|copy| Ok(copy.publish()?))
            .inspect_err(|error| eprintln!("Saving the recording as it was written: {error}"))
            .ok()
    });
    let name = match copied {
        Some(name) => name,
        None => draft.publish().map_err(|Unpublished { draft, error }| {
            draft.leave();
            error
        })?,
    };
    Ok(Some(Saved {
        path: dir.join(name).to_string_lossy().into_owned(),
        ending,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::tools::installed;
    use crowbar_fs::capture::{Claim, Kind};
    use proptest::{collection::vec, prelude::*, sample::Index};
    use std::io::{Cursor, Write};
    use std::time::{Duration, Instant};

    fn block(kind: &[u8; 4], body: usize, long: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if long {
            out.extend(1_u32.to_be_bytes());
            out.extend(kind);
            out.extend((body as u64 + LONG_HEAD).to_be_bytes());
        } else {
            out.extend((body as u32 + HEAD as u32).to_be_bytes());
            out.extend(kind);
        }
        out.resize(out.len() + body, 0xff);
        out
    }

    proptest! {
        #[test]
        fn a_cut_recording_plays_up_to_its_last_whole_fragment(
            fragments in vec((0..60_usize, 0..200_usize, any::<bool>()), 0..8), cut in any::<Index>(),
        ) {
            let mut bytes = [block(b"ftyp", 12, false), block(b"moov", 40, false)].concat();
            let mut ends = vec![0];
            for (head, body, long) in fragments {
                bytes.extend(block(b"moof", head, false));
                bytes.extend(block(b"mdat", body, long));
                ends.push(bytes.len());
            }
            let cut = cut.index(bytes.len() + 1);
            let expected = ends.iter().rev().copied().find(|end| *end <= cut).unwrap_or(0);
            let found = playable_len(&mut Cursor::new(&bytes[..cut]), cut as u64).unwrap();
            prop_assert_eq!(found, expected as u64);
        }

        #[test]
        fn any_bytes_are_read_without_failing(bytes in vec(any::<u8>(), 0..400)) {
            let found = playable_len(&mut Cursor::new(&bytes), bytes.len() as u64).unwrap();
            prop_assert!(found <= bytes.len() as u64);
        }
    }

    #[test]
    fn a_recording_with_nothing_to_play_is_removed() {
        let home = tempfile::tempdir().unwrap();
        for bytes in [
            Vec::new(),
            block(b"ftyp", 4, false),
            [block(b"moov", 4, false), block(b"moof", 4, false)].concat(),
        ] {
            let mut draft = Kind::Recording.draft(home.path(), "20261221-120000").unwrap();
            draft.write_all(&bytes).unwrap();
            assert_eq!(save(draft, Ending::Interrupted, None, Disk::PERSONS).unwrap(), None);
            assert_eq!(std::fs::read_dir(Kind::Recording.dir(home.path())).unwrap().count(), 0);
        }
    }
    /// A short recording as FFmpeg leaves it.
    fn fragmented() -> Vec<u8> {
        let output = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=60:duration=0.2",
            ])
            .args(["-movflags", "+empty_moov+default_base_moof", "-f", "mp4", "pipe:1"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    }

    #[test]
    fn a_recording_that_cannot_be_named_is_kept_and_a_later_run_saves_it() {
        const STAMP: &str = "20261221-120000";
        let mut cases = vec![(
            None,
            [
                block(b"moov", 4, false),
                block(b"moof", 4, false),
                block(b"mdat", 9, false),
            ]
            .concat(),
        )];
        let by: By<'_> = &|| Instant::now() + Duration::from_secs(20);
        if installed(&["ffmpeg"]) {
            cases.push((Some(by), fragmented()));
        }
        for (rewrite_by, bytes) in cases {
            let home = tempfile::tempdir().unwrap();
            let dir = Kind::Recording.dir(home.path());
            let mut draft = Kind::Recording.draft(home.path(), STAMP).unwrap();
            draft.write_all(&bytes).unwrap();
            std::fs::write(dir.join(format!("recording-{STAMP}.mp4")), b"taken").unwrap();
            for n in 1..1000 {
                std::fs::write(dir.join(format!("recording-{STAMP}-{n}.mp4")), b"taken").unwrap();
            }
            save(draft, Ending::Stopped, rewrite_by, Disk::PERSONS).unwrap_err();
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1001);

            let free = dir.join(format!("recording-{STAMP}-5.mp4"));
            std::fs::remove_file(&free).unwrap();
            let [abandoned] = Kind::Recording.abandoned(home.path()).unwrap().try_into().unwrap();
            let draft = loop {
                match abandoned.claim().unwrap() {
                    Claim::Draft(draft) => break draft,
                    Claim::Busy => std::thread::sleep(Duration::from_millis(1)),
                    Claim::Gone => panic!("the recording is gone"),
                }
            };
            let saved = save(draft, Ending::Interrupted, None, Disk::PERSONS).unwrap().unwrap();
            assert_eq!(saved.path, free.to_str().unwrap());
            assert_eq!(std::fs::read(free).unwrap(), bytes);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1000);
        }
    }
}
