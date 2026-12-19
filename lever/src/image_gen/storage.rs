use super::http::CancelHandle;
use super::validate::VerifiedOutputImage;
use super::{ImageGenError, ImageGenErrorKind};
use crate::sys;
use crowbar_fs::{create_private_temp, ensure_dir, refuse_symlink_ancestors, sync_parent_dir};
use crowbar_protocol::lever::GENERATED_IMAGES_DIR_NAME;
use rustix::fs::{Mode, OFlags, RenameFlags, openat, renameat_with};
use std::ffi::CString;
use std::fs::{self, Permissions};
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub(crate) enum OutputDestination {
    ManagedDir(PathBuf),
    ExplicitFile(PathBuf),
}

impl OutputDestination {
    pub(crate) fn prepare(store_dir: &Path, output_path: Option<&Path>) -> Result<Self, ImageGenError> {
        match output_path {
            None => {
                let managed = store_dir.join(GENERATED_IMAGES_DIR_NAME);
                refuse_symlink_ancestors(&managed).map_err(|err| {
                    ImageGenError::storage(format!("Managed generated-images folder is unsafe: {err}"))
                })?;
                if let Ok(meta) = fs::symlink_metadata(&managed)
                    && !meta.file_type().is_dir()
                {
                    return Err(ImageGenError::storage(format!(
                        "Managed generated-images path '{}' is not a directory.",
                        managed.display()
                    )));
                }
                Ok(Self::ManagedDir(managed))
            }
            Some(path) => {
                let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                    return Err(ImageGenError::invalid("Output path must name a file."));
                };
                if file_name.is_empty() || file_name == "." || file_name == ".." {
                    return Err(ImageGenError::invalid("Output path must name a regular file."));
                }
                let Some(parent) = path.parent() else {
                    return Err(ImageGenError::invalid("Output path has no parent directory."));
                };
                refuse_symlink_ancestors(parent).map_err(|err| {
                    ImageGenError::invalid(format!("Output path cannot traverse a symbolic link: {err}"))
                })?;
                if let Ok(meta) = fs::symlink_metadata(parent)
                    && !meta.file_type().is_dir()
                {
                    return Err(ImageGenError::invalid(format!(
                        "Output parent '{}' is not a directory.",
                        parent.display()
                    )));
                }
                match fs::symlink_metadata(path) {
                    Ok(_) => {
                        return Err(ImageGenError::already_exists(format!(
                            "Output path '{}' already exists; refusing to replace an existing target.",
                            path.display()
                        )));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(ImageGenError::invalid(format!(
                            "Could not inspect output path '{}': {err}",
                            path.display()
                        )));
                    }
                }
                Ok(Self::ExplicitFile(path.to_path_buf()))
            }
        }
    }
}

fn c_path(path: &Path) -> Result<CString, ImageGenError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| ImageGenError::invalid("Path contains an interior NUL byte."))
}

fn open_dir_nofollow(dir: &Path) -> Result<rustix::fd::OwnedFd, ImageGenError> {
    refuse_symlink_ancestors(dir)
        .map_err(|err| ImageGenError::storage(format!("Destination directory traverses a symbolic link: {err}")))?;
    let c_dir = c_path(dir)?;
    openat(
        rustix::fs::CWD,
        c_dir.as_c_str(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| {
        ImageGenError::storage(format!(
            "Could not open destination directory '{}': {err}",
            dir.display()
        ))
    })
}

fn generated_file_name(ext: &str) -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("img-{stamp}-{}.{ext}", sys::random_hex(6))
}

pub(crate) fn publish_verified_image(
    destination: &OutputDestination,
    image: &VerifiedOutputImage,
    cancel: &CancelHandle,
) -> Result<PathBuf, ImageGenError> {
    let (target_dir, target_path, enforce_dir_mode) = match destination {
        OutputDestination::ManagedDir(dir) => {
            let file_name = generated_file_name(image.format.extension());
            (dir.clone(), dir.join(file_name), true)
        }
        OutputDestination::ExplicitFile(path) => {
            let parent = path
                .parent()
                .ok_or_else(|| ImageGenError::invalid("Output path has no parent directory."))?
                .to_path_buf();
            (parent, path.clone(), false)
        }
    };

    cancel.with_publish_gate(|| {
        refuse_symlink_ancestors(&target_dir)
            .map_err(|err| ImageGenError::storage(format!("Destination directory traverses a symbolic link: {err}")))?;
        ensure_dir(&target_dir, 0o700).map_err(|err| {
            ImageGenError::storage(format!("Could not create directory '{}': {err}", target_dir.display()))
        })?;
        if enforce_dir_mode {
            fs::set_permissions(&target_dir, Permissions::from_mode(0o700)).map_err(|err| {
                ImageGenError::storage(format!(
                    "Could not enforce private mode on '{}': {err}",
                    target_dir.display()
                ))
            })?;
        }

        let dir_fd = open_dir_nofollow(&target_dir)?;
        let (temp_path, mut file) = create_private_temp(&target_dir, "image-gen", 0o600).map_err(|err| {
            ImageGenError::storage(format!(
                "Could not create temporary image file in '{}': {err}",
                target_dir.display()
            ))
        })?;

        let write_res = (|| -> Result<(), ImageGenError> {
            file.write_all(&image.bytes)
                .map_err(|err| ImageGenError::storage(format!("Could not write image file: {err}")))?;
            file.set_permissions(Permissions::from_mode(0o600))
                .map_err(|err| ImageGenError::storage(format!("Could not set private file permissions: {err}")))?;
            file.sync_all()
                .map_err(|err| ImageGenError::storage(format!("Could not sync image file: {err}")))?;
            Ok(())
        })();

        if let Err(err) = write_res {
            drop(file);
            let _ = fs::remove_file(&temp_path);
            return Err(err);
        }
        drop(file);

        let temp_name = temp_path
            .file_name()
            .ok_or_else(|| ImageGenError::storage("Temporary file has no name."))?;
        let target_name = target_path
            .file_name()
            .ok_or_else(|| ImageGenError::invalid("Output path has no file name."))?;
        let c_temp = c_path(Path::new(temp_name))?;
        let c_target = c_path(Path::new(target_name))?;

        if let Err(err) = renameat_with(
            dir_fd.as_fd(),
            c_temp.as_c_str(),
            dir_fd.as_fd(),
            c_target.as_c_str(),
            RenameFlags::NOREPLACE,
        ) {
            let _ = fs::remove_file(&temp_path);
            let io_err = std::io::Error::from(err);
            if io_err.kind() == std::io::ErrorKind::AlreadyExists {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::AlreadyExists,
                    format!(
                        "Output path '{}' appeared before publication; refusing to replace it.",
                        target_path.display()
                    ),
                ));
            }
            return Err(ImageGenError::storage(format!(
                "Could not publish image to '{}': {io_err}",
                target_path.display()
            )));
        }

        let _ = sync_parent_dir(&target_path);
        Ok(target_path)
    })
}
