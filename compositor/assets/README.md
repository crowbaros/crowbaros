# Window icons

Fulcrum embeds the [shared interface symbols](../../libs/crowbar-ui/assets/icons/README.md)
as small opacity masks and supplies the title bar ink at draw time. Each
file under [icons/](icons/) contains three 16 × 16 masks in Outline, Solid,
Duotone order, one byte per pixel in row order. The
[window symbol list](../tests/fixtures/app-ids/window-icons.json) gives
the app IDs. The window symbol in `application.alpha` covers an unknown
app until the shell supplies its launcher artwork. Supplied pixels keep
their original colors.

To rebuild the masks from the repository root and check them against
the GPUI renderer, run

```sh
cargo run --locked -p crowbar-ui --example frame_icons
cargo test --locked -p crowbar-ui --example frame_icons
```

[`robot.alpha`](robot.alpha) is a single 16 × 16 mask of the shell's original
[Agent symbol](../../apps/shell/assets/robot.svg). It stays the same shape
in all three treatments. To reproduce it, run

```sh
rsvg-convert -w 16 -h 16 apps/shell/assets/robot.svg | magick png:- -alpha extract -depth 8 gray:compositor/assets/robot.alpha
```

[`robot-96.alpha`](robot-96.alpha) is the same symbol at 96 × 96. Fulcrum
averages it down to the size of the sign on a thread's window, so the sign
is sharp at each display scale. To reproduce it, run

```sh
rsvg-convert -w 96 -h 96 apps/shell/assets/robot.svg | magick png:- -alpha extract -depth 8 gray:compositor/assets/robot-96.alpha
```

## Cursors

Each file in [cursors/](cursors/) comes from the
[original CrowbarOS cursors](../../libs/crowbar-ui/assets/cursors/README.md).
The first two bytes of each `.mask` are the hotspot's x and y on the 24 × 24
drawing. The remaining 144 × 144 pixels cover the largest supported cursor at
300%. Each pixel has three bytes in row order, one coverage value apiece for
outline, body and facet. Their sum gives alpha. `inks.rgb` holds three sRGB
triplets in that layer order for each of Outline, Solid and Duotone.

Run these commands at the repository root to regenerate the files and
compare all three families with the preview renderer.

```sh
cargo run --locked -p crowbar-ui --example cursor_masks
cargo test --locked -p crowbar-ui --example cursor_masks
```
