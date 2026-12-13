// SPDX-License-Identifier: MIT

use crowbar_theme::personalization::{Field, Source};

#[test]
fn a_locked_monospace_font_wins_in_every_app_until_unlocked() {
    let mut font = Field {
        locked: Some("IBM Plex Mono"),
        app: Some("JetBrains Mono"),
        profile: Some("Space Mono"),
        adjustment: Some("Source Code Pro"),
        variant: Some("Light Mono"),
        author: Some("Book Mono"),
        ..Field::default()
    };
    for (source, value) in [
        (Source::Locked, "IBM Plex Mono"),
        (Source::App, "JetBrains Mono"),
        (Source::Profile, "Space Mono"),
        (Source::Adjustment, "Source Code Pro"),
        (Source::Variant, "Light Mono"),
        (Source::Author, "Book Mono"),
        (Source::Default, "Monospace"),
    ] {
        let resolved = font.resolve("Monospace");
        assert_eq!((resolved.source, resolved.value), (source, value));
        assert_eq!((resolved.choice_source, resolved.choice), (source, value));
        match source {
            Source::Locked => font.locked = None,
            Source::App => font.app = None,
            Source::Profile => font.profile = None,
            Source::Adjustment => font.adjustment = None,
            Source::Variant => font.variant = None,
            Source::Author => font.author = None,
            _ => (),
        }
    }
}

#[test]
fn protected_and_accessible_presentations_leave_the_chosen_value_intact() {
    let mut material = Field {
        style: Some("Glass"),
        variant: Some("Paper"),
        fallback: Some("Opaque"),
        ..Field::default()
    };
    assert_eq!(material.resolve("Classic").source, Source::Fallback);
    assert_eq!(material.resolve("Classic").value, "Opaque");
    assert_eq!(material.resolve("Classic").choice, "Glass");
    material.fallback = None;
    assert_eq!(material.resolve("Classic").source, Source::Style);
    assert_eq!(material.resolve("Classic").value, "Glass");

    let mut accent = Field {
        locked: Some(0xff8c42),
        studio: Some(0xcccccc),
        accessibility: Some(0xffffff),
        protected: Some(0x00ff00),
        ..Field::default()
    };
    for (source, value) in [
        (Source::Protected, 0x00ff00),
        (Source::Accessibility, 0xffffff),
        (Source::Studio, 0xcccccc),
        (Source::Locked, 0xff8c42),
    ] {
        let result = accent.resolve(0);
        assert_eq!((result.source, result.value), (source, value));
        assert_eq!((result.choice_source, result.choice), (Source::Locked, 0xff8c42));
        match source {
            Source::Protected => accent.protected = None,
            Source::Accessibility => accent.accessibility = None,
            Source::Studio => accent.studio = None,
            _ => (),
        }
    }
}
