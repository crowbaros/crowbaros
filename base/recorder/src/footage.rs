// SPDX-License-Identifier: MIT
//! A recording's file once its encoder is done: what of it plays, and giving
//! it a name.

use crate::ffmpeg::{self, Finish, Rewrite};
use crowbar_fs::capture::{Draft, Unpublished};
use crowbar_fs::trash::{home_trash, move_to_trash_in};
use crowbar_protocol::recorder::{Ending, Saved};
use rustix::fs::fstatvfs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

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
pub(crate) fn plays(draft: &Draft) -> io::Result<bool> {
    Ok(playable_len(&mut draft.reader()?, draft.file().metadata()?.len())? > 0)
}

/// Cut off what follows the last whole fragment. Returns how many bytes are
/// left, which is zero when nothing plays.
fn trim(draft: &Draft) -> io::Result<u64> {
    let len = draft.file().metadata()?.len();
    let playable = playable_len(&mut draft.reader()?, len)?;
    if playable > 0 && playable < len {
        draft.file().set_len(playable)?;
    }
    Ok(playable)
}

fn rewritten(draft: &Draft, how: Rewrite<'_>, disk: Disk) -> io::Result<(Draft, u64)> {
    let len = draft.file().metadata()?.len();
    if disk.free(draft.file())? < len.saturating_add(disk.stop) {
        return Err(io::Error::other("there is no room for a second copy"));
    }
    let copy = draft.copy()?;
    ffmpeg::rewrite(draft.reader()?, copy.file(), how)?;
    let bytes = copy.file().metadata()?.len();
    if bytes == 0 {
        return Err(io::Error::other("FFmpeg wrote nothing"));
    }
    Ok((copy, bytes))
}

/// Move a recording to the person's Trash, or remove one that has nothing to
/// play. Returns whether it is in the Trash. After an error it is still on the
/// disk.
pub(crate) fn discard(draft: Draft, home: &Path) -> io::Result<bool> {
    match trim(&draft) {
        Ok(0) => return Ok(false),
        Ok(_) => {}
        Err(error) => {
            draft.leave();
            return Err(error);
        }
    }
    let dir = draft.dir().to_owned();
    let name = draft.publish().map_err(|Unpublished { draft, error }| {
        draft.leave();
        error
    })?;
    move_to_trash_in(&dir.join(&name), &home_trash(home))
        .map_err(|error| io::Error::other(format!("{error} It is saved as {name}")))?;
    Ok(true)
}

/// Give a recording its name. With `rewrite` it is first copied into a file
/// that seeks everywhere and is evenly loud, if the disk has room for both.
/// When that fails its sound is copied too, and when that fails it is saved as
/// it is. `None` means nothing in it plays, and it is removed. After an error
/// the draft is still on the disk, for a later run to save.
pub(crate) fn save(
    draft: Draft,
    ending: Ending,
    rewrite: Option<Rewrite<'_>>,
    disk: Disk,
) -> io::Result<Option<Saved>> {
    let bytes = match trim(&draft) {
        Ok(0) => return Ok(None),
        Ok(bytes) => bytes,
        Err(error) => {
            draft.leave();
            return Err(error);
        }
    };
    let dir = draft.dir().to_owned();
    let copied = rewrite.and_then(|how| {
        rewritten(&draft, how, disk)
            .or_else(|error| {
                if how.finish != Finish::Even || std::time::Instant::now() >= (how.by)() {
                    return Err(error);
                }
                eprintln!("Leaving the sound as loud as it was: {error}");
                let how = Rewrite {
                    finish: Finish::Keep,
                    ..how
                };
                rewritten(&draft, how, disk)
            })
            .and_then(|(copy, bytes)| Ok((copy.publish()?, bytes)))
            .inspect_err(|error| eprintln!("Saving the recording as it was written: {error}"))
            .ok()
    });
    let (name, bytes) = match copied {
        Some(named) => named,
        None => match draft.publish() {
            Ok(name) => (name, bytes),
            Err(Unpublished { draft, error }) => {
                draft.leave();
                return Err(error);
            }
        },
    };
    Ok(Some(Saved {
        path: dir.join(name).to_string_lossy().into_owned(),
        bytes,
        ending,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::By;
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
            let how = Rewrite {
                finish: Finish::Keep,
                length: None,
                by,
            };
            cases.push((Some(how), fragmented()));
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
            assert_eq!(saved.bytes, bytes.len() as u64);
            assert_eq!(std::fs::read(free).unwrap(), bytes);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1000);
        }
    }

    #[test]
    fn a_discard_that_fails_keeps_the_recording() {
        const STAMP: &str = "20261221-120000";
        let plays = [
            block(b"moov", 4, false),
            block(b"moof", 4, false),
            block(b"mdat", 9, false),
        ]
        .concat();
        for blocked in ["the name", "the Trash"] {
            let home = tempfile::tempdir().unwrap();
            let dir = Kind::Recording.dir(home.path());
            let mut draft = Kind::Recording.draft(home.path(), STAMP).unwrap();
            draft.write_all(&plays).unwrap();
            let taken = if blocked == "the name" {
                std::fs::write(dir.join(format!("recording-{STAMP}.mp4")), b"taken").unwrap();
                for n in 1..1000 {
                    std::fs::write(dir.join(format!("recording-{STAMP}-{n}.mp4")), b"taken").unwrap();
                }
                1000
            } else {
                std::fs::create_dir_all(home.path().join(".local/share")).unwrap();
                std::fs::write(home.path().join(".local/share/Trash"), b"in the way").unwrap();
                0
            };
            discard(draft, home.path()).unwrap_err();
            let left: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            assert_eq!(left.len(), taken + 1, "{blocked}");
            assert!(
                left.iter().any(|file| std::fs::read(file).unwrap() == plays),
                "{blocked}"
            );
        }
    }
}
