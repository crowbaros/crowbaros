use super::{
    AtFlags, Errno, File, Found, GROUP, MetadataExt, Mode, OFlags, Place, Trouble, fchmod, lost, openat, plain,
};
use rustix::fs::{CWD, linkat};
use std::io::Write;
use std::os::fd::AsRawFd;

pub(super) struct Temporary {
    pub(super) file: File,
    unnamed: bool,
}

impl Temporary {
    pub(super) fn create(folder: &File, name: &str) -> Result<Self, Trouble> {
        let private = Mode::RUSR | Mode::WUSR;
        let flags = OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let named = || -> Result<Self, Trouble> {
            let file = openat(folder, name, flags | OFlags::CREATE | OFlags::EXCL, private)?;
            Ok(Self {
                file: file.into(),
                unnamed: false,
            })
        };
        #[cfg(test)]
        if super::super::tests::staging::needs_name() {
            return named();
        }
        match openat(folder, ".", flags | OFlags::TMPFILE, private) {
            Ok(file) => Ok(Self {
                file: file.into(),
                unnamed: true,
            }),
            Err(Errno::OPNOTSUPP | Errno::ISDIR | Errno::INVAL | Errno::NOSYS) => named(),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn fill(
        mut self,
        place: &Place,
        name: &str,
        then: &Found,
        expected_group: Option<u32>,
    ) -> Result<u32, Trouble> {
        let inherited = self.file.metadata()?.gid();
        #[cfg(test)]
        let inherited = super::super::tests::staging::inherited(inherited);
        if expected_group.is_some_and(|expected| expected != inherited) {
            return Err(lost(GROUP).into());
        }
        #[cfg(test)]
        super::super::tests::staging::before_write(&mut self.file, &then.bytes)?;
        self.file.write_all(&then.bytes)?;
        if self.file.metadata()?.gid() != inherited {
            return Err(lost(GROUP).into());
        }
        if place.integration && !plain(&self.file) {
            return Err(
                lost("The project folder adds file attributes that Lever can’t preserve. No files changed.").into(),
            );
        }
        fchmod(&self.file, Mode::from_raw_mode(then.entry.mode))?;
        self.file.sync_all()?;
        if self.unnamed {
            let source = format!("/proc/self/fd/{}", self.file.as_raw_fd());
            linkat(CWD, source, &place.folder, name, AtFlags::SYMLINK_FOLLOW)?;
        }
        place.folder.sync_all()?;
        Ok(inherited)
    }
}
