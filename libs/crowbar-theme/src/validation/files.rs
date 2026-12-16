// SPDX-License-Identifier: MIT

use super::{
    Result, ValidationError,
    json::{self, Field},
};
use crate::{
    artwork::{self, MAX_RECIPE_BYTES, Recipe},
    images,
    preferences::Wallpaper,
    store::{MAX_JSON_BYTES, ShellAssetName, builtin_background_path, read_bundle_file as read},
    validate_filename,
};
use crowbar_fs::ReadError;
use image::ImageFormat;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

enum Source<'a> {
    Folder(&'a Path),
    Package(&'a BTreeMap<String, Vec<u8>>),
}

pub(super) struct Bundle<'a> {
    pub(super) manifest: Value,
    source: Source<'a>,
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
            source: Source::Folder(root),
        })
    }

    pub(super) fn package(files: &'a BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let bytes = files
            .get("theme.json")
            .ok_or_else(|| ValidationError::invalid("theme.json", "missing manifest"))?;
        if bytes.len() as u64 > MAX_JSON_BYTES {
            return Err(ValidationError::invalid("theme.json", "manifest exceeds 256 KiB"));
        }
        Ok(Self {
            manifest: json::parse(bytes, "")?,
            source: Source::Package(files),
        })
    }

    fn read(&self, name: &Path, limit: u64) -> std::result::Result<Vec<u8>, ReadError> {
        match &self.source {
            Source::Folder(root) => read(root, name, limit),
            Source::Package(files) => {
                let bytes = name
                    .to_str()
                    .and_then(|name| files.get(name))
                    .ok_or_else(|| ReadError::NotFound(std::io::ErrorKind::NotFound.into()))?;
                if bytes.len() as u64 > limit {
                    return Err(ReadError::TooLarge { max_bytes: limit });
                }
                Ok(bytes.clone())
            }
        }
    }

    pub(super) fn variant(&self, file: &Field<'_>, path: &str) -> Result<Value> {
        let name = filename(file)?;
        if !name.ends_with(".json") {
            return Err(file.invalid("expected a .json file in variants"));
        }
        let bytes = self
            .read(&Path::new("variants").join(name), MAX_JSON_BYTES)
            .map_err(|e| ValidationError::read(&file.path, e))?;
        json::parse(&bytes, path)
    }

    pub(super) fn image(&self, folder: &str, file: &Field<'_>, limit: u64) -> Result<Vec<u8>> {
        let name = filename(file)?;
        let local = Path::new(folder).join(name);
        let read_error = |error, file_limit| match error {
            ReadError::TooLarge { .. } if limit < file_limit => file.invalid("images across the chain exceed 128 MiB"),
            error => ValidationError::read(&file.path, error),
        };
        if folder != "previews" && artwork::is_recipe(&local) {
            let bytes = self
                .read(&local, limit.min(MAX_RECIPE_BYTES))
                .map_err(|error| read_error(error, MAX_RECIPE_BYTES))?;
            Recipe::decode(&bytes).map_err(|error| file.invalid(error))?;
            return Ok(bytes);
        }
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
        let bytes = self
            .read(&local, limit)
            .or_else(|error| {
                if matches!(self.source, Source::Folder(_))
                    && folder == "backgrounds"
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
            .map_err(|error| read_error(error, images::MAX_FILE))?;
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
