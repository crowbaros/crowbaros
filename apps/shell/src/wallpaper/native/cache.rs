// SPDX-License-Identifier: MIT

use super::Target;
use crowbar_theme::procedural::RENDER_VERSION;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, renameat, statat, unlinkat};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(test)]
mod tests;

const FORMAT: &[u8] = b"crowbar-original-rgba-v1";
const SLOTS: [&str; 4] = ["0.rgba", "1.rgba", "2.rgba", "3.rgba"];
const TEMP: &str = "drawing.tmp";
const CHUNK: usize = 256 * 1024;

pub(super) fn location() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".cache"))
        })
        .map(|base| base.join("crowbaros-shell/originals"))
}

fn key(target: &Target, renderer: u32) -> [u8; 32] {
    Sha256::new()
        .chain_update(FORMAT)
        .chain_update(renderer.to_le_bytes())
        .chain_update([0])
        .chain_update(target.family.as_bytes())
        .chain_update([0])
        .chain_update(target.file.as_bytes())
        .chain_update([0])
        .chain_update(target.width.to_le_bytes())
        .chain_update(target.height.to_le_bytes())
        .finalize()
        .into()
}

pub(super) fn pixels(
    root: Option<&Path>,
    target: &Target,
    cancelled: &dyn Fn() -> bool,
    draw: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    if cancelled() {
        return None;
    }
    let id = key(target, RENDER_VERSION);
    let cache = root.and_then(Cache::open);
    if let Some(bytes) = cache.as_ref().and_then(|c| c.load(&id, target.bytes(), cancelled)) {
        return (!cancelled()).then_some(bytes);
    }
    if cancelled() {
        return None;
    }
    let bytes = draw()?;
    if cancelled() || bytes.len() != target.bytes() {
        return None;
    }
    if let Some(cache) = cache {
        cache.save(&id, &bytes, cancelled);
    }
    (!cancelled()).then_some(bytes)
}

struct Cache(File);

impl Cache {
    fn open(root: &Path) -> Option<Self> {
        crowbar_fs::refuse_symlink_ancestors(root).ok()?;
        crowbar_fs::ensure_dir(root, 0o700).ok()?;
        let dir = crowbar_fs::open_dir_beneath_nofollow(Path::new("/"), root.strip_prefix("/").ok()?).ok()?;
        let meta = dir.metadata().ok()?;
        (meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o077 == 0).then_some(Self(dir))
    }

    fn entry(&self, name: &str) -> Option<([u8; 32], File, SystemTime)> {
        let info = statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile {
            return None;
        }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut file = File::from(openat(&self.0, name, flags, Mode::empty()).ok()?);
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.mode() & 0o077 != 0
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return None;
        }
        let mut id = [0; 32];
        file.read_exact(&mut id).ok()?;
        Some((id, file, meta.modified().ok()?))
    }

    fn load(&self, id: &[u8; 32], len: usize, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        let mut file = SLOTS
            .into_iter()
            .filter_map(|name| self.entry(name))
            .find(|(key, _, _)| key == id)?
            .1;
        if file.metadata().ok()?.len() != len as u64 + 64 {
            return None;
        }
        let mut hash = Sha256::new().chain_update(id);
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        while bytes.len() < len {
            if cancelled() {
                return None;
            }
            let start = bytes.len();
            bytes.resize((start + CHUNK).min(len), 0);
            file.read_exact(&mut bytes[start..]).ok()?;
            hash.update(&bytes[start..]);
        }
        let mut expected = [0; 32];
        file.read_exact(&mut expected).ok()?;
        (expected == <[u8; 32]>::from(hash.finalize()) && file.read(&mut [0]).ok()? == 0).then_some(bytes)
    }

    fn slot(&self, id: &[u8; 32]) -> &'static str {
        let mut empty = None;
        let mut oldest = None;
        let mut slot = SLOTS[0];
        for name in SLOTS {
            let Some((key, _, modified)) = self.entry(name) else {
                empty.get_or_insert(name);
                continue;
            };
            if &key == id {
                return name;
            }
            if oldest.is_none_or(|time| modified < time) {
                slot = name;
                oldest = Some(modified);
            }
        }
        empty.unwrap_or(slot)
    }

    fn save(&self, id: &[u8; 32], bytes: &[u8], cancelled: &dyn Fn() -> bool) {
        if self.0.try_lock().is_err() {
            return;
        }
        let slot = self.slot(id);
        let _ = unlinkat(&self.0, TEMP, AtFlags::empty());
        if self.write(slot, id, bytes, cancelled).is_err() {
            let _ = unlinkat(&self.0, TEMP, AtFlags::empty());
        }
    }

    fn write(&self, slot: &str, id: &[u8; 32], bytes: &[u8], cancelled: &dyn Fn() -> bool) -> io::Result<()> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut file = File::from(openat(&self.0, TEMP, flags, Mode::RUSR | Mode::WUSR)?);
        let mut hash = Sha256::new().chain_update(id);
        file.write_all(id)?;
        for chunk in bytes.chunks(CHUNK) {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            hash.update(chunk);
            file.write_all(chunk)?;
        }
        file.write_all(&hash.finalize())?;
        renameat(&self.0, TEMP, &self.0, slot)?;
        Ok(())
    }
}
