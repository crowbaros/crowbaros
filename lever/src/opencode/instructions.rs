use crate::runtime_dir::{open_lever_runtime_subdir, sweep_regular_files_at};
use std::ffi::OsStr;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;

fn folder(runtime: Option<&OsStr>, create: bool) -> Result<(OwnedFd, PathBuf), String> {
    open_lever_runtime_subdir(runtime, crate::sys::current_uid(), "instructions", create, true)
}

pub(super) fn sweep() {
    sweep_in(std::env::var_os("XDG_RUNTIME_DIR").as_deref());
}

pub(super) fn sweep_in(runtime: Option<&OsStr>) {
    if let Ok((folder, _)) = folder(runtime, false) {
        sweep_regular_files_at(folder.as_fd(), crate::sys::current_uid(), |name| name.ends_with(b".md"));
    }
}

pub(super) struct InstructionFile(PathBuf);

impl InstructionFile {
    pub(super) fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub(super) fn path_for(thread: &str) -> Option<PathBuf> {
        let (_, folder) = folder(std::env::var_os("XDG_RUNTIME_DIR").as_deref(), true).ok()?;
        Some(folder.join(format!("{thread}.md")))
    }

    pub(super) fn hold(&self, text: Option<&str>) -> Result<(), String> {
        let written = match text {
            Some(text) => crowbar_fs::write_private_atomic(&self.0, text.as_bytes()),
            None => std::fs::remove_file(&self.0),
        };
        match written {
            Err(error) if text.is_some() || error.kind() != std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&self.0);
                Err("Lever could not write them for OpenCode. Check the free space.".into())
            }
            _ => Ok(()),
        }
    }
}

impl Drop for InstructionFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
