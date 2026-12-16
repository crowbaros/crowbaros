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
