# Window icons

Each `.alpha` file holds the opacity of the matching SVG in
[`apps/shell/assets/`](../../apps/shell/assets/), one byte per pixel,
16 pixels across and 16 down. Fulcrum draws these masks in white.
The shell supplies launcher icons in colour when an entry has one.

To render a mask from the repository root, substitute its name for `settings`.

```sh
rsvg-convert -w 16 -h 16 apps/shell/assets/settings.svg | magick png:- -alpha extract -depth 8 gray:compositor/assets/settings.alpha
```
