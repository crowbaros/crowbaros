# CrowbarOS cursors

These 33 original CrowbarOS drawings are distributed under the repository's
[MIT license](../../../../LICENSE). They have no external font or image
dependencies. Each uses a 24 × 24 view box. The [catalog](../../src/cursors.rs)
pairs each shape with its click point on that grid and supplies the three
families' colors. `#111` marks the outline, `#fff` the body and `#aaa` the
facet. The two contrasting edges keep the pointer visible on light and dark
surfaces. Duotone uses a neutral facet so the preview also works in Studio Mode.

Studio Settings paints the SVGs directly. Fulcrum uses
[embedded masks](../../../../compositor/assets/README.md#cursors) made from
the same drawings. Move also covers all-scroll and all-resize. Help covers
drag-and-drop ask. The arrow covers an unknown shape.
