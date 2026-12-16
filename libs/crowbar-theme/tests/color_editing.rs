// SPDX-License-Identifier: MIT

use crowbar_theme::editing::ColorFormat;

#[test]
fn precise_color_entry_and_round_trips_use_the_same_srgb_swatch() {
    use ColorFormat::{Hex, Hsl, Oklch, Rgb};

    for (format, entry, expected) in [
        (Hex, " #49d7E8 ", 0x49d7e8),
        (Rgb, "rgb(73, 215, 232)", 0x49d7e8),
        (Rgb, "73 215 232", 0x49d7e8),
        (Hsl, "hsl(120 100% 50%)", 0x00ff00),
        (Hsl, "240, 100, 50", 0x0000ff),
        (Oklch, "oklch(62.79554% 0.257683 29.2339)", 0xff0000),
        (Oklch, "0.5 0 0", 0x636363),
    ] {
        let swatch = format.parse(entry).unwrap();
        assert_eq!(swatch.rgb, expected, "{entry}");
        assert!(!swatch.gamut_mapped, "{entry}");
    }
    for (format, value) in [
        (Hex, "#abcd"),
        (Rgb, "256 0 0"),
        (Rgb, "0 0 0 0.25"),
        (Rgb, "1,,2,3"),
        (Rgb, "10.5 0 0"),
        (Hsl, "nan 10% 50%"),
        (Hsl, "30 101% 10%"),
        (Oklch, "0.5 -0.01 10"),
        (Oklch, "2.1 0.1 10"),
        (Oklch, "50% inf 10"),
        (Oklch, "50% 0.2 NaN"),
    ] {
        assert!(format.parse(value).is_err(), "{value}");
    }
    let vivid = Oklch.parse("0.7 0.4 40").unwrap();
    assert!(vivid.gamut_mapped);
    assert!(vivid.rgb > 0xfe0000);
    for rgb in (0..=0xffffff)
        .step_by(4093)
        .chain([0xff0000, 0x00ff00, 0x0000ff, 0xffffff, 0x808080])
    {
        for format in ColorFormat::ALL {
            let label = format.format(rgb);
            assert_eq!(format.parse(&label).unwrap().rgb, rgb, "{rgb:06x} as {label}");
        }
    }
}

#[test]
fn ramps_and_vision_simulations_are_display_only_and_use_linear_light() {
    use crowbar_theme::editing::{Vision, ramp};
    let tones = ramp(0x49d7e8);
    assert!(
        tones
            .windows(2)
            .all(|p| { crowbar_theme::relative_luminance(p[1]) > crowbar_theme::relative_luminance(p[0]) })
    );
    for grey in ramp(0x888888) {
        let (r, g, b) = crowbar_theme::rgb_components(grey);
        assert_eq!((r, g), (g, b));
    }
    assert_eq!(Vision::Standard.show(0x49d7e8), 0x49d7e8);
    assert_eq!(Vision::Protanopia.show(0xff0000), 0x6d5f00);
    assert_eq!(Vision::Deuteranopia.show(0xff0000), 0xa39000);
    assert_eq!(Vision::Tritanopia.show(0xff0000), 0xff000f);
    for mode in Vision::ALL {
        assert_eq!(mode.show(0), 0);
        assert_eq!(mode.show(0x808080), 0x808080);
        assert_eq!(mode.show(0xffffff), 0xffffff);
    }
}
