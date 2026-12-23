use crate::runtime_dir::open_lever_runtime_subdir;
use std::path::PathBuf;

/// The private file one thread's OpenCode reads the person's instructions
/// from. It is written before a session opens and stays as it is until the
/// next one.
pub(super) struct InstructionFile(PathBuf);

impl InstructionFile {
    pub(super) fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub(super) fn path_for(thread: &str) -> Option<PathBuf> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR");
        let uid = crate::sys::current_uid();
        let (_, folder) = open_lever_runtime_subdir(runtime.as_deref(), uid, "instructions", true, true).ok()?;
        Some(folder.join(format!("{thread}.md")))
    }

    pub(super) fn hold(&self, text: Option<&str>) -> Result<(), String> {
        let written = match text {
            Some(text) => crowbar_fs::write_private_atomic(&self.0, text.as_bytes()),
            None => std::fs::remove_file(&self.0),
        };
        match written {
            Err(error) if text.is_some() || error.kind() != std::io::ErrorKind::NotFound => {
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
