# Porcelain

Porcelain 1.0.1 is a standalone [v2 family](../../../../docs/appearance/theme-spec.md).
Daylight is the default and opens on **Sunlit Clay**. A cobalt focus ring
stands apart from teal actions on warm white surfaces.
Dark opens on **Inlay**. It pairs blue-black surfaces with ivory text, a pale
blue focus ring and celadon actions. Both variants reserve leaf green for
success messages. Each variant has 16 terminal inks.
Dark lifts both black slots to gray. Daylight uses warm, dark neutrals for
both white slots.

Daylight uses danger `#9c343b`
for legible [selected rows and controls](../../../../docs/appearance/collection.md#readability).

## Artwork and rights

These are static 2560 × 1440 sRGB WebPs in Daylight order. Dark puts Inlay
first and keeps the other four in the same order.
The [manifest](theme.json) credits the family and each work separately.

| Study | Composition | Seed | Bytes |
| --- | --- | ---: | ---: |
| [Sunlit Clay](wallpapers/sunlit-clay.webp) | Signature · Window light falls across a painted vase and a bowl of tea | 33891 | 205,954 |
| [Paper Skiff](wallpapers/paper-skiff.webp) | Landscape · A sail crosses the reflection of ink-wash hills | 44373 | 415,108 |
| [Slip](wallpapers/slip.webp) | Abstract · One gilt edge separates folds of ivory and blue glaze | 95331 | 331,154 |
| [Steep](wallpapers/steep.webp) | Minimal · A window reflected in tea, seen from above | 75687 | 193,492 |
| [Inlay](wallpapers/inlay.webp) | Branded · A single line of CrowbarOS Ice (`#49d7e8`) circles a fluted lamp | 25937 | 187,188 |

The five images total **1,332,896 bytes**. With the 2,942-byte manifest, the
offline payload is **1,335,838 bytes**. This counts file contents before
packaging. The renderer and this guide stay with the source. The
[installed entries](../../README.md#installed-originals) share the art.

Copyright (c) 2026 CrowbarOS contributors. Both palettes, the renderer and
all five images are original work under the [MIT license](../../../../LICENSE).
Modification and redistribution are permitted. Include the copyright and
permission notices with copies or substantial portions. The artwork uses
no outside images, fonts, logos or other source assets. No rights are pending.

## Native rendering

The optional [procedural feature](../../README.md#procedural-wallpaper)
draws all five studies at the display's physical size. Both variants use
the family ID `porcelain` and the exact WebP filename from the table. The
installed WebPs remain available as fallbacks.

The [Rust painters](../../src/procedural/porcelain/) use the seeds above
and center a cover crop of the 2560 × 1440 composition. Sunlit Clay keeps
the light on the vessel profiles as the display size changes. Paper Skiff
anchors the pines to the same ridge on every display and samples the
landscape again for each ripple. Grain is drawn per physical pixel.
A 32:9 crop trims the upper leaves and the foot of the bowl in Sunlit Clay
and the top of the sun in Paper Skiff.

Rust draws the curves and ovals directly. Edge coverage, floating-point
rounding and WebP compression can change individual color values. The
painter needs neither Python nor Cairo.

Run the [painter tests](../../tests/families/procedural/porcelain.rs) with
`cargo test --locked -p crowbar-theme --features procedural --test families procedural::porcelain::`.

## Reproduce offline

[porcelain.py](source/porcelain.py) draws the forms with NumPy and Cairo,
adds seeded grain and encodes RGB pixels with ImageMagick at WebP quality
92, method 6. Viewing the images requires no generator.

These commands render a separate copy, compare the bytes and test the
family from the repository root.

```sh
family=libs/crowbar-theme/collection/porcelain
python3 "$family/source/porcelain.py" target/porcelain/reproduction
diff -qr "$family/wallpapers" target/porcelain/reproduction
wc -c "$family/theme.json" "$family"/wallpapers/*.webp
cargo test --locked --all-features -p crowbar-theme --test families bundles::porcelain::
```

Two renders matched byte for byte with Python 3.14.10, NumPy 2.5.5,
Pycairo 1.29.2, Cairo 1.18.6, ImageMagick 7.1.2-36 and libwebp 1.6.0.
Other numerical libraries or encoder versions may change the bytes.

## Static review

The [offline tests](../../tests/families/bundles/porcelain.rs) resolve both variants with
an empty catalog and reopen flattened copies with all five wallpapers
and with palettes alone. Both variants passed all 76 [shared contrast
checks](../../src/review/mod.rs). These are the lowest ratios in each
group, rounded down to three decimal places.

| Variant | Text | Control edges | Focus on surfaces | Focus on selections | ANSI | Status |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Daylight | 4.696:1 | 3.173:1 | 10.278:1 | 7.984:1 | 5.022:1 | 5.805:1 |
| Dark | 4.708:1 | 3.143:1 | 10.067:1 | 7.068:1 | 5.548:1 | 7.489:1 |

Static layouts used the 17 shared scenes and the bundled fonts. The dashed
focus outline remained distinct from the tinted selection, including on
pale rows. In both variants the tightest text pair was selected terminal
text against the line color.

Each study was inspected at 16:9 and in centered cover crops at 2560 × 1080,
820 × 660 and 810 × 1440. Static windows, a bar and a dock covered parts of
the wide and small landscape crops in both palettes. The wide bar clears
the upper leaves. A small window can hide part of the cup or lamp. Portrait
keeps both vessels and the sail in view but trims the outer foliage.

Physical daylight and dark-room viewing, live app and shell rendering,
high-DPI output, compositor effects and trusted surfaces remain unreviewed.
