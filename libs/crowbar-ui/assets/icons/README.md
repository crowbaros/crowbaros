# CrowbarOS interface icons

The [catalog](../../src/icons.rs) embeds three 24 × 24 SVGs for each symbol.
[Outline](outline/) uses rounded strokes. [Solid](solid/) uses filled silhouettes
and transparent cutouts. [Duotone](duotone/) uses the same ink at two intensities.
All three work as alpha masks. GPUI supplies the foreground color at draw time.

## Sources

All of these drawings are original CrowbarOS work under the repository's
[MIT license](../../../../LICENSE). Each name below identifies the file of
that name in all three directories. The sources are the original
[shell](https://github.com/crowbaros/crowbaros/tree/5f8f522c51e047b070613e940ed3ff2c6a7ca373/apps/shell/assets)
and [Files](https://github.com/crowbaros/crowbaros/tree/5f8f522c51e047b070613e940ed3ff2c6a7ca373/apps/files/assets)
drawings and new geometry drawn for this family. No external icon pack or
font is required.

| Geometry | Symbols |
| --- | --- |
| Shell controls and app silhouettes | `application`, `apps`, `arrow-left`, `arrow-right`, `bluetooth`, `brightness`, `browser`, `check`, `chevron-down`, `chevron-left`, `chevron-right`, `chevron-up`, `clock`, `close`, `copy`, `crop`, `cut`, `display`, `ellipse`, `file`, `highlight`, `image`, `line`, `lock`, `microphone`, `more`, `muted`, `number`, `palette`, `pencil`, `plus`, `pointer`, `power`, `reboot`, `rectangle`, `redact`, `redo`, `robot`, `sample`, `search`, `settings`, `spotlight`, `suspend`, `terminal`, `text`, `undo`, `volume`, `wifi` |
| Files controls, file types and folders | `archive`, `audio`, `columns`, `drive`, `file-code`, `file-text`, `folder`, `folder-plus`, `help`, `list`, `open-external`, `panel-right`, `pin`, `sort`, `split`, `trash`, `video` |
| Files folder with an inset symbol for the contents | `documents`, `downloads`, `music`, `pictures`, `videos` |
| New status, action, settings and app drawings | `arrow-down`, `arrow-up`, `bluetooth-off`, `calculator`, `camera`, `camera-off`, `caps-lock`, `favorite`, `info`, `keyboard`, `link`, `microphone-off`, `minus`, `monitor`, `package`, `pause`, `person`, `refresh`, `transfer`, `wifi-off` |

The approved [CrowbarOS marks](../../../../apps/shell/assets/README.md)
and [harness marks](../harness-marks/README.md) stay separate.
The generic application symbol is a window with a title bar and sidebar.
It stands in for unavailable launcher artwork. An app's own artwork keeps
its original colors.

## Desktop and window symbols

The [exporter](../../examples/frame_icons.rs) reads the [app IDs and symbols](../../../../compositor/tests/fixtures/app-ids/window-icons.json).
It draws the Outline symbol on a dark tile for each [scalable desktop icon](../../../../base/desktop/icons/)
and produces the [title bar masks](../../../../compositor/assets/README.md)
for all three treatments. The files share the source drawings' MIT license.
Base installs the scalable icons for Calc, Editor, Files, Monitor, Software,
Studio Settings, Theme Studio, Transfer and Viewer. These are fallback images for
menus that do not follow a CrowbarOS appearance. Each tile has a single
SVG viewport so readers with SVG Tiny support can draw the symbol.

Run `cargo run --locked -p crowbar-ui --example frame_icons` to export
and `cargo test --locked -p crowbar-ui --example frame_icons` to compare
the files and their rendered shapes with the originals.

## Checking a drawing

Keep all three views of a symbol together in the catalog. Check the
silhouette at 12, 16 and 24 pixels on both dark and light backgrounds.
A change of state needs a shape cue, such as the slash on a muted
microphone. Run `cargo test --locked -p crowbar-ui --test icons` to
rasterize the family with the same renderer that draws the desktop.
