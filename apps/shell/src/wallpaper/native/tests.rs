// SPDX-License-Identifier: MIT

use super::*;
use gpui::{DevicePixels, size};

fn pixels(width: i32, height: i32) -> Size<DevicePixels> {
    size(DevicePixels(width), DevicePixels(height))
}

fn ember(file: &str) -> OriginalArtwork {
    OriginalArtwork {
        family: "ember".into(),
        file: file.into(),
        theme_id: "ember".into(),
    }
}

#[test]
fn only_a_matching_bundled_revision_outside_studio_mode_can_select_a_painter() {
    use crate::wallpaper::CustomWallpaper;
    use crowbar_theme::wallpaper::Info;
    let art = OriginalArtwork {
        theme_id: "ember-daylight".into(),
        ..ember("ash-isle.webp")
    };
    let revision = "cd".repeat(16);
    let mut active = crowbar_theme::ActiveTheme::fallback();
    active.theme_id.clone_from(&art.theme_id);
    active.background = Some(art.file.clone());
    active.background_revision = Some(revision.clone());
    let mut catalog = ThemeCatalog {
        active_in_catalog: false,
        active,
        themes: Vec::new(),
        shipped_backgrounds: Vec::new(),
        original_family: Some(art.family.clone()),
    };
    let mut picture = CustomWallpaper {
        info: Info {
            revision,
            width: 1,
            height: 1,
            origin: Origin::Bundled,
        },
        original: Some(art.clone()),
        rgba: vec![0, 0, 0, 255],
    }
    .into_render_image()
    .unwrap();
    assert_eq!(selected(Some(&picture), Some(&catalog), false), Some(&art));
    assert!(selected(None, Some(&catalog), false).is_none());
    assert!(selected(Some(&picture), None, false).is_none());
    assert!(selected(Some(&picture), Some(&catalog), true).is_none());
    catalog.active.studio = true;
    assert!(selected(Some(&picture), Some(&catalog), false).is_none());
    catalog.active.studio = false;
    for family in [None, Some("glacier".into())] {
        catalog.original_family = family;
        assert!(selected(Some(&picture), Some(&catalog), false).is_none());
    }
    catalog.original_family = Some(art.family.clone());
    for origin in [Origin::Ambiguous, Origin::Personal] {
        picture.info.origin = origin;
        assert!(selected(Some(&picture), Some(&catalog), false).is_none());
    }
    picture.info.origin = Origin::Bundled;
    for hint in [
        None,
        Some(ember("ash-isle.webp")),
        Some(OriginalArtwork {
            file: "blue-vent.webp".into(),
            ..art.clone()
        }),
        Some(OriginalArtwork {
            family: "unknown".into(),
            ..art.clone()
        }),
    ] {
        picture.original = hint;
        assert!(selected(Some(&picture), Some(&catalog), false).is_none());
    }
    picture.original = Some(art);
    for revision in [None, Some("de".repeat(16))] {
        catalog.active.background_revision = revision;
        assert!(selected(Some(&picture), Some(&catalog), false).is_none());
    }
}

#[test]
fn equal_displays_share_a_frame_and_unusable_or_excess_targets_keep_the_fallback() {
    let mut state = Native::default();
    let art = ember("caldera.webp");
    let a = pixels(7680, 4320);
    let b = pixels(8192, 4096);
    let screens = [
        pixels(0, 10),
        pixels(-1, 1),
        pixels(16385, 1),
        pixels(8192, 4097),
        a,
        a,
        b,
        pixels(3840, 2160),
    ];
    state.sync(Some(&art), screens);
    assert_eq!(state.targets.len(), 2);
    let first = state.start().unwrap();
    assert_eq!(first.target.size(), a);
    assert!(state.start().is_none());
    state.sync(Some(&art), [b, a]);
    assert!(!first.cancelled());
    assert!(state.finish(None).is_none());
    assert_eq!(state.start().unwrap().target.size(), b);
    assert!(state.finish(None).is_none());
    assert!(state.start().is_none());
    state.sync(Some(&art), (1..=12).map(|n| pixels(n, 10)));
    assert_eq!(state.targets.len(), 4);
}

#[test]
fn a_late_frame_cannot_replace_the_latest_selection_even_when_switching_back() {
    let mut state = Native::default();
    let first = ember("open-vein.webp");
    let second = ember("lava-glass.webp");
    let size = pixels(96, 54);
    state.sync(Some(&first), [size]);
    let pending = state.start().unwrap();
    let late = pending.draw().unwrap();
    state.sync(Some(&second), [size]);
    assert!(pending.cancelled());
    assert!(state.start().is_none());
    state.sync(Some(&first), [size]);
    assert!(state.finish(Some(late)).is_none());
    assert!(state.image(size).is_none());
    let active = state.start().unwrap();
    assert_eq!(state.finish(active.draw()), Some(size));
    let shown = state.image(size).unwrap();
    assert_eq!(shown.size(0), size);
    state.sync(Some(&first), [size, size]);
    assert!(state.start().is_none());
    assert!(Arc::ptr_eq(&shown, &state.image(size).unwrap()));
    let evicted = state.sync(None, [size]);
    assert!(Arc::ptr_eq(&shown, &evicted[0]));
    assert!(state.image(size).is_none());
    assert!(state.start().is_none());
}

#[test]
fn same_named_studies_are_distinct_on_disk_and_in_a_new_shell_session() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("cache");
    let size = pixels(128, 72);
    let render = |family: &str| {
        let art = OriginalArtwork {
            family: family.into(),
            file: "fold.webp".into(),
            theme_id: family.into(),
        };
        let mut state = Native {
            directory: Some(directory.clone()),
            ..Default::default()
        };
        state.sync(Some(&art), [size]);
        let job = state.start().unwrap();
        assert_eq!(state.finish(job.draw()), Some(size));
        state.image(size).unwrap().as_bytes(0).unwrap().to_vec()
    };
    let graphite = render("graphite");
    let afterglow = render("afterglow");
    assert_ne!(graphite, afterglow);
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);
    assert_eq!(render("afterglow"), afterglow);
    assert_eq!(render("graphite"), graphite);
}

#[test]
fn a_native_frame_above_the_photo_limit_reaches_gpui_without_resizing() {
    let temp = tempfile::tempdir().unwrap();
    let mut state = Native {
        directory: Some(temp.path().join("test")),
        ..Default::default()
    };
    let art = OriginalArtwork {
        family: "graphite".into(),
        file: "fold.webp".into(),
        theme_id: "graphite".into(),
    };
    let size = pixels(3440, 1440);
    state.sync(Some(&art), [size]);
    let job = state.start().unwrap();
    let bytes = job.target.bytes();
    assert!(bytes > crowbar_theme::wallpaper::MAX_FILE_BYTES);
    let frame = job.draw().unwrap();
    assert_eq!(frame.size(0), size);
    let data = frame.as_bytes(0).unwrap();
    assert_eq!(data.len(), bytes);
    let cached = cache::pixels(job.directory.as_deref(), &job.target, &|| false, || None).unwrap();
    assert_eq!(cached.len(), bytes);
    assert!(
        data.as_chunks::<4>()
            .0
            .iter()
            .zip(cached.as_chunks::<4>().0)
            .all(|(&bgra, rgba)| { bgra == [rgba[2], rgba[1], rgba[0], 255] })
    );
    assert_eq!(state.finish(Some(frame)), Some(size));
    assert!(state.image(pixels(1440, 3440)).is_none());
}
