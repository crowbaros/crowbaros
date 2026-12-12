// SPDX-License-Identifier: MIT

use super::{
    Result, ValidationError,
    json::{self, Field},
};
use crate::{
    images,
    preferences::Wallpaper,
    store::{MAX_JSON_BYTES, ShellAssetName, builtin_background_path},
    validate_filename,
};
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use image::ImageFormat;
use serde_json::Value;
use std::{io::Read, os::unix::fs::MetadataExt, path::Path};

pub(super) struct Bundle<'a> {
    pub(super) manifest: Value,
    root: &'a Path,
}

impl<'a> Bundle<'a> {
    pub(super) fn open(path: &'a Path, prefix: &str) -> Result<Self> {
        let raw = path.as_os_str().as_encoded_bytes();
        let requires_directory = raw.ends_with(b"/") || raw.ends_with(b"/.");
        let path = path.components().as_path();
        crowbar_fs::refuse_symlink_ancestors(path)
            .map_err(|_| ValidationError::invalid(prefix, "symbolic links are not allowed"))?;
        let metadata = path
            .symlink_metadata()
            .map_err(|e| ValidationError::read(prefix, e.into()))?;
        let (root, name) = if metadata.is_dir() {
            (path, Path::new("theme.json"))
        } else {
            if requires_directory {
                return Err(ValidationError::invalid(prefix, "expected a local bundle directory"));
            }
            let name = path
                .file_name()
                .ok_or_else(|| ValidationError::invalid(prefix, "expected a local bundle path"))?;
            let root = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            (root, Path::new(name))
        };
        let bytes = read(root, name, MAX_JSON_BYTES).map_err(|e| ValidationError::read(prefix, e))?;
        Ok(Self {
            manifest: json::parse(&bytes, prefix)?,
            root,
        })
    }

    pub(super) fn variant(&self, file: &Field<'_>, path: &str) -> Result<Value> {
        let name = filename(file)?;
        if !name.ends_with(".json") {
            return Err(file.invalid("expected a .json file in variants"));
        }
        let bytes = read(self.root, &Path::new("variants").join(name), MAX_JSON_BYTES)
            .map_err(|e| ValidationError::read(&file.path, e))?;
        json::parse(&bytes, path)
    }

    pub(super) fn image(&self, folder: &str, file: &Field<'_>, limit: u64) -> Result<Vec<u8>> {
        let name = filename(file)?;
        let extension = Path::new(name).extension().and_then(|s| s.to_str()).unwrap_or_default();
        let format = match extension.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "bmp" => ImageFormat::Bmp,
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::WebP,
            "tif" | "tiff" => ImageFormat::Tiff,
            _ => return Err(file.invalid("expected a PNG, JPEG, BMP, GIF, WebP or TIFF image")),
        };
        let local = Path::new(folder).join(name);
        let bytes = read(self.root, &local, limit)
            .or_else(|error| {
                if folder == "backgrounds"
                    && matches!(error, ReadError::NotFound(_))
                    && Wallpaper::ALL
                        .iter()
                        .any(|wallpaper| wallpaper.background_filename() == name)
                    && let Some(path) = builtin_background_path(name, ShellAssetName::OwnThenShipped)
                    && let (Some(root), Some(leaf)) = (path.parent(), path.file_name())
                {
                    return read(root, Path::new(leaf), limit);
                }
                Err(error)
            })
            .map_err(|error| match error {
                ReadError::TooLarge { .. } if limit < images::MAX_FILE => {
                    file.invalid("images across the chain exceed 128 MiB")
                }
                error => ValidationError::read(&file.path, error),
            })?;
        if image::guess_format(&bytes).ok() != Some(format) {
            return Err(file.invalid("image data does not match the filename"));
        }
        images::decode(&bytes).map_err(|_| file.invalid("invalid image or image exceeds the decode limits"))?;
        Ok(bytes)
    }
}

fn filename<'a>(field: &Field<'a>) -> Result<&'a str> {
    let name = field.text()?;
    if validate_filename(name).is_err() || name.contains(':') || name.contains(char::is_control) {
        return Err(field.invalid("expected a plain local filename of at most 255 bytes"));
    }
    Ok(name)
}

fn read(root: &Path, name: &Path, limit: u64) -> std::result::Result<Vec<u8>, ReadError> {
    let (file, meta) = open_regular_beneath_nofollow(root, name, Some(limit))?;
    if meta.nlink() != 1 {
        return Err(ReadError::NotRegularFile);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ReadError::TooLarge { max_bytes: limit });
    }
    Ok(bytes)
}
