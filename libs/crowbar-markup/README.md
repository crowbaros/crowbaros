# crowbar-markup

The headless raster editor used by [Screenshot](../../apps/shell/src/screenshot.rs).
The host owns capture, input widgets, toolbars, clipboard and file operations.
The library has no window system dependency.

## Selecting pixels

Use `LassoView` to map a point inside the preview to logical coordinates
and to draw the bounds of a `Region` after a resize. Supply positive logical
and preview sizes. `Aspect` constrains a drag starting inside the image.
`Region::pixels` clips either drag direction to the source and includes every
partially selected edge pixel. A click or an empty intersection selects nothing.

## Editing

Create a `Document` with the source pixels, display scale and a bundled
`Font`. Screenshot passes Manrope Regular from `crowbar-ui`. The editor
uses the same face for measuring, resizing and drawing text and numbered marks.
The type parameter on `Editor` holds the host's input widget while a label is
open. Use `()` for headless editing.

Pass the usable center and size of the editing area as a `Canvas`.
`Viewport::image` converts pointer positions to image coordinates, including
the crop offset. Use `Tool::for_key` for shortcuts and `Editor::choose` to
select a tool or cycle its variants. A gesture starts with `begin` and updates
with `motion`. Render `picture()` for a live preview. `finish` commits a
change to history and `cancel` drops the gesture.

`Picture::render` returns the cropped RGBA pixels with the layers applied.
Solid, Blur and Mosaic replace every covered pixel. Blur smooths a generated
pattern so the hidden picture cannot affect the result. The document and undo history
retain the original pixels, so export only the rendered image when sharing
a redaction.

Run `cargo test --locked -p crowbar-markup` for the geometry and rendering
checks and `cargo test --locked -p crowbaros-shell screenshot` for the overlay.
