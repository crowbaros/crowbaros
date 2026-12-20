// SPDX-License-Identifier: MIT
//! Save a normalized image that the shell can read through Base's launcher.
use crate::image_document::LoadedImage;
use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_theme::wallpaper::{MAX_EDGE, MAX_PIXELS, Status};

/// Reduce before rotating so even a large source needs only one bounded output.
fn normalized(image: &LoadedImage, frame: usize, turns: u8) -> Result<image::RgbaImage, String> {
    let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(image.width, image.height, image.frame(frame))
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

pub(crate) type Photo<'a> = (&'a LoadedImage, usize, u8);

pub(crate) fn change(shown: Status, photo: Option<Photo<'_>>) -> Result<(), String> {
    let paths = AppearancePaths::for_user().map_err(|e| e.message)?;
    change_in(&paths, shown, photo)
}

fn change_in(paths: &AppearancePaths, shown: Status, photo: Option<Photo<'_>>) -> Result<(), String> {
    let expected = appearance::load_wallpaper_for_edit(paths, shown).map_err(|e| e.message)?;
    if let Some((image, frame, turns)) = photo {
        let pixels = normalized(image, frame, turns)?;
        appearance::set_personal_wallpaper(paths, &expected, pixels.width(), pixels.height(), pixels.as_raw())
            .map_err(|e| e.to_string())
    } else {
        appearance::follow_theme_wallpaper(paths, &expected)
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::wallpaper;
    use std::{fs, path::Path};

    fn paths(dir: &Path) -> AppearancePaths {
        AppearancePaths::in_dir(dir.into(), dir.join("system-themes"))
    }

    fn save_in(paths: &AppearancePaths, image: &LoadedImage, turns: u8) -> Result<(), String> {
        let shown = paths
            .theme_store()
            .display_appearance()
            .map_err(|e| e.to_string())?
            .wallpaper_status();
        change_in(paths, shown, Some((image, 0, turns)))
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
                    change_in(&paths, shown, Some((&image, frame, turns))).unwrap();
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
        let design = appearance::save_custom_theme(
            &paths,
            "Harbor",
            palette.colors,
            palette.appearance,
            &[first, second],
            false,
        )
        .unwrap();
        appearance::apply_theme_result(&paths, &design.id, Some("second.png")).unwrap();
        save_in(&paths, &example(), 1).unwrap();
        let pinned = store.display_appearance().unwrap();
        assert!(pinned.wallpaper_pinned());
        change_in(&paths, pinned.wallpaper_status(), None).unwrap();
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
        assert!(change_in(&paths, shown, None).is_err());
        assert_eq!(store.display_appearance().unwrap(), saved);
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
        let output = normalized(&source, 0, 1).unwrap();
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
        assert_eq!(normalized(&second, 1, 0).unwrap().get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(normalized(&first, 0, 0).unwrap().get_pixel(1, 0).0, [255, 0, 0, 255]);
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
