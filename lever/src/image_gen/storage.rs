use super::ImageGenError;
use super::http::CancelHandle;
use super::validate::VerifiedOutputImage;
use crate::{runtime_dir, sys};
use crowbar_fs::open_dir_beneath_nofollow;
use crowbar_protocol::lever::GENERATED_IMAGES_DIR_NAME;
use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with, statat};
use rustix::io::Errno;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const PRIVATE: Mode = Mode::from_raw_mode(0o700);
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);

#[derive(Debug)]
pub(crate) struct OutputDestination {
    directory: PathBuf,
    name: Option<OsString>,
    anchor: File,
    anchor_path: PathBuf,
}

fn storage_error(err: impl std::fmt::Display) -> ImageGenError {
    ImageGenError::storage(format!("Could not save the generated image: {err}"))
}

fn verify_directory(path: &Path, directory: &File) -> Result<(), ImageGenError> {
    let relative = path.strip_prefix("/").map_err(storage_error)?;
    let reopened = open_dir_beneath_nofollow(Path::new("/"), relative).map_err(storage_error)?;
    let actual = reopened.metadata().map_err(storage_error)?;
    let expected = directory.metadata().map_err(storage_error)?;
    if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino()) {
        return Err(ImageGenError::storage("The image destination folder was replaced."));
    }
    Ok(())
}

impl OutputDestination {
    pub(crate) fn prepare(store_dir: &Path, output_path: Option<&Path>) -> Result<Self, ImageGenError> {
        let (directory, name) = if let Some(path) = output_path {
            let Some((parent, name)) = path.parent().zip(path.file_name()) else {
                return Err(ImageGenError::invalid("Output path must name a file."));
            };
            (parent.to_owned(), Some(name.to_owned()))
        } else {
            (
                std::path::absolute(store_dir)
                    .map_err(storage_error)?
                    .join(GENERATED_IMAGES_DIR_NAME),
                None,
            )
        };
        let mut anchor_path = PathBuf::from("/");
        let mut anchor = File::open(&anchor_path).map_err(storage_error)?;
        let relative = directory
            .strip_prefix("/")
            .map_err(|_| ImageGenError::invalid("Output path must be absolute."))?;
        for component in relative.components() {
            let Component::Normal(part) = component else {
                return Err(ImageGenError::invalid("Output path must use plain folder names."));
            };
            match openat(&anchor, part, DIRECTORY, Mode::empty()) {
                Ok(child) => {
                    anchor = File::from(child);
                    anchor_path.push(part);
                }
                Err(Errno::NOENT) => break,
                Err(err) => {
                    return Err(ImageGenError::invalid(format!(
                        "Could not open the output folder without following symbolic links: {err}"
                    )));
                }
            }
        }
        if anchor_path == directory
            && let Some(file) = &name
        {
            match statat(&anchor, file.as_os_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(_) => {
                    return Err(ImageGenError::already_exists(
                        "The output path already exists. Choose a new file.",
                    ));
                }
                Err(Errno::NOENT) => {}
                Err(err) => return Err(storage_error(err)),
            }
        }
        Ok(Self {
            directory,
            name,
            anchor,
            anchor_path,
        })
    }

    fn open_directory(&self) -> Result<File, ImageGenError> {
        verify_directory(&self.anchor_path, &self.anchor)?;
        let mut current = self.anchor.try_clone().map_err(storage_error)?;
        for part in self
            .directory
            .strip_prefix(&self.anchor_path)
            .map_err(storage_error)?
            .components()
        {
            let Component::Normal(name) = part else {
                return Err(ImageGenError::invalid("Output path must use plain folder names."));
            };
            if let Err(err) = mkdirat(&current, name, PRIVATE)
                && err != Errno::EXIST
            {
                return Err(storage_error(err));
            }
            current = File::from(openat(&current, name, DIRECTORY, Mode::empty()).map_err(storage_error)?);
        }
        if self.name.is_none() {
            sys::fchmod(&current, 0o700).map_err(storage_error)?;
        }
        Ok(current)
    }
}

pub(crate) fn publish_verified_image(
    destination: &OutputDestination,
    image: &VerifiedOutputImage,
    cancel: &CancelHandle,
) -> Result<PathBuf, ImageGenError> {
    if cancel.is_cancelled() {
        return Err(ImageGenError::cancelled());
    }
    let directory = destination.open_directory()?;
    let name = destination
        .name
        .clone()
        .unwrap_or_else(|| format!("img-{}.{}", sys::random_hex(16), image.format.extension()).into());
    let temporary = format!(".image-{}.tmp", sys::random_hex(16));
    let mut file = runtime_dir::open_private_file_at(directory.as_fd(), &temporary).map_err(storage_error)?;
    let result = (|| {
        file.write_all(&image.bytes).map_err(storage_error)?;
        file.sync_all().map_err(storage_error)?;
        verify_directory(&destination.directory, &directory)?;
        let actual = statat(&directory, temporary.as_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(storage_error)?;
        let expected = file.metadata().map_err(storage_error)?;
        if actual.st_dev != expected.dev() || actual.st_ino != expected.ino() {
            return Err(ImageGenError::storage("The staged image was replaced."));
        }
        cancel.with_publish_gate(|| {
            renameat_with(
                &directory,
                temporary.as_str(),
                &directory,
                name.as_os_str(),
                RenameFlags::NOREPLACE,
            )
            .map_err(|err| match err {
                Errno::EXIST => {
                    ImageGenError::already_exists("The output file appeared during generation. Nothing was replaced.")
                }
                _ => storage_error(io::Error::from(err)),
            })
        })
    })();
    if let Err(err) = result {
        runtime_dir::unlink_at(directory.as_fd(), &temporary);
        return Err(err);
    }
    let _ = directory.sync_all();
    Ok(destination.directory.join(name))
}
