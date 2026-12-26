use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

const MAX_RECORD_BYTES: u64 = 1 << 20;
pub(super) const ENDING: &str = ".json";
pub(super) const NEW: &str = ".new";

pub(super) fn open(folder: &Path, owner: u32) -> io::Result<File> {
    DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let folder = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(folder)?;
    let meta = folder.metadata()?;
    if meta.uid() != owner || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "others than root can open its folder",
        ));
    }
    Ok(folder)
}

pub(super) fn save(folder: &Path, owner: u32, name: &str, bytes: &[u8]) -> io::Result<()> {
    let opened = open(folder, owner)?;
    let new = folder.join(format!("{name}{NEW}"));
    put(bytes, &new, &folder.join(format!("{name}{ENDING}"))).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })?;
    opened.sync_all()
}

fn put(bytes: &[u8], new: &Path, named: &Path) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(new, named)
}

pub(super) fn read(folder: &Path, name: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(folder.join(format!("{name}{ENDING}")))?
        .take(MAX_RECORD_BYTES)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn names(folder: &Path, ending: &str) -> io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut names = Vec::new();
    for entry in entries {
        if let Some(name) = entry?.file_name().to_str().and_then(|name| name.strip_suffix(ending)) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}
