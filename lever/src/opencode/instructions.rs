use crate::runtime_dir::{open_lever_runtime_subdir, sweep_regular_files_at};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Component, Path, PathBuf};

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

fn as_opencode_names(folder: &str) -> PathBuf {
    let mut name = PathBuf::new();
    for part in Path::new(folder).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(name.pop()),
            part => name.push(part),
        }
    }
    name
}

pub(super) struct InstructionFile {
    path: PathBuf,
    held: Option<String>,
    folders: HashMap<PathBuf, Option<String>>,
}

impl InstructionFile {
    pub(super) fn at(path: PathBuf) -> Self {
        Self {
            path,
            held: None,
            folders: HashMap::new(),
        }
    }

    pub(super) fn path_for(thread: &str) -> Option<PathBuf> {
        let (_, folder) = folder(std::env::var_os("XDG_RUNTIME_DIR").as_deref(), true).ok()?;
        Some(folder.join(format!("{thread}.md")))
    }

    pub(super) fn folder_opened(&mut self, folder: &str) {
        self.folders
            .entry(as_opencode_names(folder))
            .or_insert_with(|| self.held.clone());
    }

    pub(super) fn differs_in(&self, folder: &str, text: Option<&str>) -> bool {
        self.folders
            .get(&as_opencode_names(folder))
            .is_some_and(|known| known.as_deref() != text)
    }

    pub(super) fn hold(&mut self, text: Option<&str>) -> Result<(), String> {
        self.held = None;
        let written = match text {
            Some(text) => crowbar_fs::write_private_atomic(&self.path, text.as_bytes()),
            None => std::fs::remove_file(&self.path),
        };
        match written {
            Err(error) if text.is_some() || error.kind() != std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&self.path);
                Err("Lever could not write them for OpenCode. Check the free space.".into())
            }
            _ => {
                self.held = text.map(str::to_owned);
                Ok(())
            }
        }
    }
}

impl Drop for InstructionFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
