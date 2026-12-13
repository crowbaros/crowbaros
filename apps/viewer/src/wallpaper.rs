// SPDX-License-Identifier: MIT
//! Save a normalized image that the shell can read through Base's launcher.
use crate::image_document::LoadedImage;
use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_theme::wallpaper::{MAX_EDGE, MAX_PIXELS};

/// Reduce before rotating so even a large source needs only one bounded output.
fn normalized(image: &LoadedImage, turns: u8) -> Result<image::RgbaImage, String> {
    let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(image.width, image.height, image.rgba.as_slice())
        .ok_or("The image has invalid dimensions")?;
    if image.width == 0 || image.height == 0 {
        return Err("The image is empty".into());
    }
    let scale = (f64::from(MAX_EDGE) / f64::from(image.width.max(image.height)))
        .min((MAX_PIXELS as f64 / (f64::from(image.width) * f64::from(image.height))).sqrt())
        .min(1.);
    let width = ((f64::from(image.width) * scale).floor() as u32).max(1);
    let height = ((f64::from(image.height) * scale).floor() as u32).max(1);
    let resized = image::imageops::resize(&source, width, height, image::imageops::FilterType::Triangle);
    Ok(match turns % 4 {
        1 => image::imageops::rotate90(&resized),
        2 => image::imageops::rotate180(&resized),
        3 => image::imageops::rotate270(&resized),
        _ => resized,
    })
}

fn save_in(paths: &AppearancePaths, image: &LoadedImage, turns: u8) -> Result<(), String> {
    let (expected, _) = appearance::load_for_edit(paths).map_err(|e| e.message)?;
    let pixels = normalized(image, turns)?;
    appearance::set_personal_wallpaper(paths, &expected, pixels.width(), pixels.height(), pixels.as_raw())
        .map_err(|e| e.to_string())
}

pub(crate) fn save(image: &LoadedImage, turns: u8) -> Result<(), String> {
    save_in(&AppearancePaths::for_user().map_err(|e| e.message)?, image, turns)
}

pub(crate) fn restore() -> Result<(), String> {
    let paths = AppearancePaths::for_user().map_err(|e| e.message)?;
    let (expected, _) = appearance::load_for_edit(&paths).map_err(|e| e.message)?;
    appearance::restore_wallpaper(&paths, &expected).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::wallpaper;
    use std::{fs, path::Path};

    fn paths(dir: &Path) -> AppearancePaths {
        AppearancePaths::in_dir(dir.into(), dir.join("system-themes"))
    }

    fn example() -> LoadedImage {
        LoadedImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            metadata: vec![],
        }
    }
    #[test]
    fn saves_rotation_and_changes_revision_on_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        save_in(&paths(tmp.path()), &example(), 1).unwrap();
        let store = paths(tmp.path()).theme_store();
        let initial = store.saved_appearance().unwrap().unwrap();
        let first = initial.wallpaper_bytes(&store).unwrap().unwrap();
        assert_eq!(initial.theme_id(), "nullkeel-dark");
        assert_eq!(initial.revision(), 1);
        let (info, rgba) = wallpaper::decode(&first).unwrap();
        assert_eq!(info.origin, wallpaper::Origin::Personal);
        assert_eq!((info.width, info.height), (1, 2));
        assert_eq!(rgba, example().rgba);
        save_in(&paths(tmp.path()), &example(), 0).unwrap();
        let updated = store.saved_appearance().unwrap().unwrap();
        let second = updated.wallpaper_bytes(&store).unwrap().unwrap();
        let (new_info, rgba) = wallpaper::decode(&second).unwrap();
        assert_ne!(info.revision, new_info.revision);
        assert_eq!((new_info.width, new_info.height), (2, 1));
        assert_eq!(rgba, example().rgba);
        assert_eq!(store.wallpaper_info().unwrap(), Some(new_info));
        assert!(tmp.path().join("appearance.lock").is_file());
        assert_eq!(updated.revision(), initial.revision() + 1);
        assert_eq!(initial.wallpaper_bytes(&store).unwrap(), Some(first));
        for dir in [store.config_dir(), &store.appearance_directory()] {
            assert!(
                fs::read_dir(dir)
                    .unwrap()
                    .all(|e| !e.unwrap().file_name().as_encoded_bytes().starts_with(b"."))
            );
        }
    }
    #[test]
    fn wide_images_fit_the_transfer_budget() {
        let source = LoadedImage {
            width: 8192,
            height: 600,
            rgba: vec![128; 8192 * 600 * 4],
            metadata: vec![],
        };
        let output = normalized(&source, 1).unwrap();
        assert!(output.width().max(output.height()) <= MAX_EDGE);
        assert!(u64::from(output.width()) * u64::from(output.height()) <= MAX_PIXELS);
    }
    #[test]
    fn failure_preserves_existing_wallpaper() {
        let tmp = tempfile::tempdir().unwrap();
        save_in(&paths(tmp.path()), &example(), 0).unwrap();
        let store = paths(tmp.path()).theme_store();
        let before = store.saved_appearance().unwrap().unwrap();
        let pixels = before.wallpaper_bytes(&store).unwrap().unwrap();
        let mut invalid = example();
        invalid.rgba.clear();
        assert!(save_in(&paths(tmp.path()), &invalid, 0).is_err());
        let after = store.saved_appearance().unwrap().unwrap();
        assert_eq!(after, before);
        assert_eq!(after.wallpaper_bytes(&store).unwrap(), Some(pixels));
    }
    #[test]
    fn refuses_symlinked_configuration_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let real_dir = tmp.path().join("real");
        fs::create_dir(&real_dir).unwrap();
        let linked_dir = tmp.path().join("linked");
        std::os::unix::fs::symlink(&real_dir, &linked_dir).unwrap();
        assert!(save_in(&paths(&linked_dir), &example(), 0).is_err());
        assert_eq!(fs::read_dir(&real_dir).unwrap().count(), 0);
        let nested = linked_dir.join("appearance");
        assert!(save_in(&paths(&nested), &example(), 0).is_err());
        assert_eq!(fs::read_dir(&real_dir).unwrap().count(), 0);
    }
}
