// SPDX-License-Identifier: MIT
//! Save a normalized image that the shell can read through Base's launcher.
mod tools;

use crate::{app::Raster, image_document::LoadedImage, large_image};
use crowbar_actions::appearance::{self, AppearancePaths, WallpaperTarget};
use crowbar_theme::wallpaper::{MAX_EDGE, MAX_PIXELS, Status};
use std::sync::{Arc, atomic::AtomicBool};
pub(crate) use tools::{follow_tools, pin_tools};

pub(crate) enum Photo<'a> {
    Image(&'a LoadedImage, usize, u8),
    Winner(&'a Raster),
    Frame(&'a image::RgbaImage),
}

fn dimensions((width, height): (u32, u32)) -> Result<(u32, u32), String> {
    if width == 0 || height == 0 {
        return Err("The image is empty".into());
    }
    let scale = (f64::from(MAX_EDGE) / f64::from(width.max(height)))
        .min((MAX_PIXELS as f64 / (f64::from(width) * f64::from(height))).sqrt())
        .min(1.);
    let side = |size| ((f64::from(size) * scale).floor() as u32).max(1);
    Ok((side(width), side(height)))
}

impl Photo<'_> {
    fn own_size(&self) -> (u32, u32) {
        let (size, turns) = match self {
            Self::Image(image, _, turns) => (
                image
                    .original
                    .as_ref()
                    .map_or((image.width, image.height), large_image::Original::dimensions),
                *turns,
            ),
            Self::Winner(raster) => (raster.dimensions(), 0),
            Self::Frame(pixels) => (pixels.dimensions(), 0),
        };
        if turns % 2 == 0 { size } else { (size.1, size.0) }
    }

    fn normalized(self, cancelled: &Arc<AtomicBool>) -> Result<image::RgbaImage, String> {
        let original = |source: &large_image::Original| {
            let size = source.dimensions();
            source.region(large_image::full(size), dimensions(size)?, cancelled)
        };
        let (size, rgba, turns) = match self {
            Self::Image(image, frame, turns) => {
                if let Some(source) = &image.original {
                    return original(&source.rotated(turns));
                }
                ((image.width, image.height), image.frame(frame), turns)
            }
            Self::Winner(raster) => {
                if let Some(source) = &raster.original {
                    return original(source);
                }
                return Photo::Frame(&raster.pixels()?).normalized(cancelled);
            }
            Self::Frame(pixels) => (pixels.dimensions(), pixels.as_raw().as_slice(), 0),
        };
        let (width, height) = dimensions(size)?;
        let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(size.0, size.1, rgba)
            .ok_or("The image has invalid dimensions")?;
        let resized = image::imageops::resize(&source, width, height, image::imageops::FilterType::Triangle);
        Ok(match turns % 4 {
            1 => image::imageops::rotate90(&resized),
            2 => image::imageops::rotate180(&resized),
            3 => image::imageops::rotate270(&resized),
            _ => resized,
        })
    }
}

pub(crate) fn is_followable(target: WallpaperTarget, shown: Status) -> bool {
    match target {
        WallpaperTarget::Desktop => shown.pinned(),
        WallpaperTarget::Lock => shown.lock_is_personal(),
    }
}

pub(crate) fn change(
    target: WallpaperTarget,
    shown: Status,
    photo: Option<Photo<'_>>,
    cancelled: &Arc<AtomicBool>,
) -> Result<(), String> {
    let paths = AppearancePaths::for_user().map_err(|e| e.message)?;
    change_in(&paths, target, shown, photo, cancelled)
}

fn change_in(
    paths: &AppearancePaths,
    target: WallpaperTarget,
    shown: Status,
    photo: Option<Photo<'_>>,
    cancelled: &Arc<AtomicBool>,
) -> Result<(), String> {
    let expected = appearance::load_wallpaper_for_edit(paths, shown).map_err(|e| e.message)?;
    if let Some(photo) = photo {
        let own = photo.own_size();
        let pixels = photo.normalized(cancelled)?;
        let (width, height) = pixels.dimensions();
        match target {
            WallpaperTarget::Desktop => {
                appearance::set_personal_wallpaper(paths, &expected, own, width, height, pixels.as_raw())
            }
            WallpaperTarget::Lock => {
                appearance::set_personal_lock_wallpaper(paths, &expected, own, width, height, pixels.as_raw())
            }
        }
    } else {
        match target {
            WallpaperTarget::Desktop => appearance::follow_theme_wallpaper(paths, &expected),
            WallpaperTarget::Lock => appearance::follow_desktop_wallpaper(paths, &expected),
        }
        .map(drop)
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::appearance::{AppearanceChange, WallpaperChange};
    use crowbar_theme::wallpaper;
    use std::{fs, path::Path};

    fn paths(dir: &Path) -> AppearancePaths {
        AppearancePaths::in_dir(dir.into(), dir.join("system-themes"))
    }

    const DESKTOP: WallpaperTarget = WallpaperTarget::Desktop;
    const LOCK: WallpaperTarget = WallpaperTarget::Lock;

    fn pin_in(
        paths: &AppearancePaths,
        target: WallpaperTarget,
        image: &LoadedImage,
        frame: usize,
        turns: u8,
    ) -> Result<(), String> {
        let shown = paths
            .theme_store()
            .display_appearance()
            .map_err(|e| e.to_string())?
            .wallpaper_status();
        let photo = Photo::Image(image, frame, turns);
        change_in(paths, target, shown, Some(photo), &Arc::default())
    }

    fn save_in(paths: &AppearancePaths, image: &LoadedImage, turns: u8) -> Result<(), String> {
        pin_in(paths, DESKTOP, image, 0, turns)
    }

    fn lock_pixels(paths: &AppearancePaths) -> (wallpaper::Info, Vec<u8>) {
        let store = paths.theme_store();
        let saved = store.display_appearance().unwrap();
        let bytes = saved.lock_wallpaper_bytes(&store).unwrap().unwrap();
        let (info, pixels) = wallpaper::decode(&bytes).unwrap();
        (info, pixels.to_vec())
    }

    fn example() -> LoadedImage {
        LoadedImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            metadata: vec![],
            original: None,
            native_format: None,
            animation: None,
        }
    }
    #[gpui::test]
    fn pin_and_copy_export_the_frame_on_screen_while_another_is_rendering(cx: &mut gpui::TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("spinner.webp");
        fs::write(&input, include_bytes!("testdata/two-frames.webp")).unwrap();
        let paths = paths(tmp.path());
        let store = paths.theme_store();
        cx.update(crate::init);
        let (viewer, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(input.clone()), w, cx));
        win.run_until_parked();
        for visible in [0, 1] {
            let shown = store.display_appearance().unwrap().wallpaper_status();
            let expected = win.update(|_, cx| {
                viewer.update(cx, |view, cx| {
                    view.step_frame(true, cx);
                    let (image, frame, turns) = view.displayed_photo().unwrap();
                    assert_eq!(frame, visible);
                    assert!(image.frame(visible)[visible * 2] > 200);
                    change_in(
                        &paths,
                        DESKTOP,
                        shown,
                        Some(Photo::Image(&image, frame, turns)),
                        &Arc::default(),
                    )
                    .unwrap();
                    view.copy(cx);
                    image.frame(visible).to_vec()
                })
            });
            win.run_until_parked();
            let saved = store
                .display_appearance()
                .unwrap()
                .wallpaper_bytes(&store)
                .unwrap()
                .unwrap();
            assert!(
                wallpaper::decode(&saved).unwrap().1 == expected,
                "Pinned the wrong frame"
            );
            win.update(|_, cx| {
                let item = cx.read_from_clipboard().unwrap();
                let [gpui::ClipboardEntry::Image(png)] = item.entries() else {
                    panic!("Expected an image")
                };
                assert!(
                    image::load_from_memory(&png.bytes).unwrap().into_rgba8().into_raw() == expected,
                    "Copied the wrong frame"
                );
            });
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
    fn following_after_rotating_a_photo_restores_the_last_picture_of_the_current_design() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let store = paths.theme_store();
        let first = tmp.path().join("first.png");
        let second = tmp.path().join("second.png");
        for (file, value) in [(&first, 1u8), (&second, 77)] {
            image::RgbaImage::from_pixel(1, 1, image::Rgba([value, 30, 60, 255]))
                .save(file)
                .unwrap();
        }
        let palette = crowbar_theme::builtin::nord();
        let design = store
            .save_custom_theme("Harbor", palette.colors, palette.appearance, &[first, second])
            .unwrap();
        appearance::apply(
            &paths,
            &AppearanceChange {
                theme: Some(design.id),
                wallpaper: Some(WallpaperChange::Background("second.png".into())),
                ..Default::default()
            },
        )
        .unwrap();
        save_in(&paths, &example(), 1).unwrap();
        let pinned = store.display_appearance().unwrap();
        assert!(pinned.wallpaper_pinned());
        change_in(&paths, DESKTOP, pinned.wallpaper_status(), None, &Arc::default()).unwrap();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.theme_id(), "harbor");
        assert_eq!(saved.identity(&store).selected_background(), Some("second.png"));
        let bytes = saved.wallpaper_bytes(&store).unwrap().unwrap();
        assert_eq!(wallpaper::decode(&bytes).unwrap().1, [77, 30, 60, 255]);
    }

    #[test]
    fn following_cannot_replace_another_picture_pinned_since_the_inspector_was_drawn() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let store = paths.theme_store();
        save_in(&paths, &example(), 0).unwrap();
        let shown = store.display_appearance().unwrap().wallpaper_status();
        save_in(&paths, &example(), 1).unwrap();
        let saved = store.display_appearance().unwrap();
        assert!(change_in(&paths, DESKTOP, shown, None, &Arc::default()).is_err());
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    #[test]
    fn a_lock_screen_pin_keeps_the_frame_the_turn_and_the_size_and_leaves_the_desktop_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let store = paths.theme_store();
        save_in(&paths, &example(), 0).unwrap();
        let desktop = |saved: &crowbar_theme::store::SavedAppearance| {
            (saved.wallpaper_bytes(&store).unwrap(), saved.wallpaper().clone())
        };
        let before = desktop(&store.display_appearance().unwrap());

        pin_in(&paths, LOCK, &example(), 0, 2).unwrap();
        let (info, pixels) = lock_pixels(&paths);
        assert_eq!(info.origin, wallpaper::Origin::Personal);
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(pixels, [&example().rgba[4..], &example().rgba[..4]].concat());

        let mut wide = example();
        (wide.width, wide.height) = (5000, 2);
        wide.rgba = [9, 80, 120, 255].repeat(10_000);
        pin_in(&paths, LOCK, &wide, 0, 1).unwrap();
        let (info, _) = lock_pixels(&paths);
        assert_eq!((info.own_size(), info.height), ((2, 5000), MAX_EDGE));

        let input = tmp.path().join("spinner.webp");
        fs::write(&input, include_bytes!("testdata/two-frames.webp")).unwrap();
        let first = Arc::new(crate::image_document::load_image(&input).unwrap());
        let second = first.at_frame(1, Default::default()).unwrap();
        pin_in(&paths, LOCK, &second, 1, 0).unwrap();
        assert_eq!(lock_pixels(&paths).1, second.frame(1));

        let frame = image::RgbaImage::from_pixel(3, 2, image::Rgba([4, 90, 200, 255]));
        let shown = store.display_appearance().unwrap().wallpaper_status();
        change_in(&paths, LOCK, shown, Some(Photo::Frame(&frame)), &Arc::default()).unwrap();
        assert_eq!(lock_pixels(&paths).1, frame.into_raw());

        let saved = store.display_appearance().unwrap();
        assert_eq!(desktop(&saved), before);
        assert!(saved.wallpaper_status().lock_is_personal());
        change_in(&paths, LOCK, saved.wallpaper_status(), None, &Arc::default()).unwrap();
        let followed = store.display_appearance().unwrap();
        assert!(followed.lock_wallpaper().is_none() && !followed.wallpaper_status().lock_is_personal());
        assert_eq!(desktop(&followed), before);
    }

    #[test]
    fn a_stale_viewer_can_neither_replace_nor_release_a_newer_lock_screen_picture() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let store = paths.theme_store();
        pin_in(&paths, LOCK, &example(), 0, 0).unwrap();
        let shown = store.display_appearance().unwrap().wallpaper_status();
        pin_in(&paths, LOCK, &example(), 0, 1).unwrap();
        let saved = store.display_appearance().unwrap();
        let image = example();
        for photo in [Some(Photo::Image(&image, 0, 2)), None] {
            assert!(change_in(&paths, LOCK, shown, photo, &Arc::default()).is_err());
            assert_eq!(store.display_appearance().unwrap(), saved);
        }
    }

    #[test]
    fn a_large_picture_pins_original_detail_at_wallpaper_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.svg");
        fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="8192" height="1536"><rect width="8192" height="1536" fill="red"/><rect x="4096" width="2" height="1536" fill="blue"/></svg>"#).unwrap();
        let source = crate::image_document::load_image(&path).unwrap();
        assert_eq!((source.width, source.height), (2048, 384));
        let paths = paths(dir.path());
        save_in(&paths, &source, 1).unwrap();
        let store = paths.theme_store();
        let wallpaper = store
            .display_appearance()
            .unwrap()
            .wallpaper_bytes(&store)
            .unwrap()
            .unwrap();
        let (info, pixels) = wallpaper::decode(&wallpaper).unwrap();
        assert_eq!((info.width, info.height), (768, 4096));
        let line = 768 * 2048 * 4;
        assert_eq!(&pixels[line..line + 4], &[0, 0, 255, 255]);
        assert_eq!(&pixels[line - 4..line], &[255, 0, 0, 255]);
        let held = Raster::photo(&source, 0, 1).unwrap();
        let winner = Photo::Winner(&held).normalized(&Arc::default()).unwrap();
        assert_eq!(winner.dimensions(), (info.width, info.height));
        assert!(winner.as_raw() == pixels);
        assert!(Photo::Winner(&held).normalized(&Arc::new(true.into())).is_err());
    }

    #[test]
    fn wide_images_fit_the_transfer_budget() {
        let source = LoadedImage {
            width: 8192,
            height: 600,
            rgba: vec![128; 8192 * 600 * 4],
            metadata: vec![],
            original: None,
            native_format: None,
            animation: None,
        };
        let output = Photo::Image(&source, 0, 1).normalized(&Arc::default()).unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(file.as_file());
            for pixel in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                let data = image::RgbaImage::from_pixel(2, 1, image::Rgba(pixel));
                encoder.encode_frame(image::Frame::new(data)).unwrap();
            }
        }
        let first = std::sync::Arc::new(crate::image_document::load_image(file.path()).unwrap());
        let second = first.clone().at_frame(1, Default::default()).unwrap();
        assert_eq!(
            Photo::Image(&second, 1, 0)
                .normalized(&Arc::default())
                .unwrap()
                .get_pixel(0, 0)
                .0,
            [0, 0, 255, 255]
        );
        assert_eq!(
            Photo::Image(&first, 0, 0)
                .normalized(&Arc::default())
                .unwrap()
                .get_pixel(1, 0)
                .0,
            [255, 0, 0, 255]
        );
        assert!(output.width().max(output.height()) <= MAX_EDGE);
        assert!(u64::from(output.width()) * u64::from(output.height()) <= MAX_PIXELS);
    }
    #[test]
    fn a_reduced_photo_remembers_its_own_size_as_it_is_turned() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let mut wide = example();
        (wide.width, wide.height) = (5000, 2);
        wide.rgba = [9, 80, 120, 255].repeat(10_000);
        for (turns, own) in [(0, (5000, 2)), (1, (2, 5000)), (2, (5000, 2)), (3, (2, 5000))] {
            save_in(&paths, &wide, turns).unwrap();
            let saved = paths.theme_store().saved_appearance().unwrap().unwrap();
            let info = saved.wallpaper_info().unwrap();
            assert_eq!(info.own_size(), own, "{turns}");
            assert!(info.width.max(info.height) < 5000);
        }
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
