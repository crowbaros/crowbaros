# Bundled fonts

The original Manrope variable font and IBM Plex Mono Regular come from the
CrowbarOS brand kit. Their OFL notices are retained alongside them.
The unmodified IBM Plex Mono SemiBold and Bold faces come from
[Google Fonts at 99c71a05](https://github.com/google/fonts/tree/99c71a05dd6b9e1224bd42d3ecef52ad91f72f65/ofl/ibmplexmono).
That revision includes the same Regular face and [SIL Open Font License](IBMPlexMono-OFL.txt).

| IBM Plex Mono | SHA-256 |
| --- | --- |
| Regular | `6a3412f058c7d8dfd9170c41e85ade48e5156ecb89356110ca57a0a27734af46` |
| SemiBold | `d3c38e55c78f5b0f28009fddba4834ec503278936a5986032424c9bd2d23aa46` |
| Bold | `ac27abd6450a64dd94467580a02fe6235156d5b92f2926ebbc8e7489df64e0be` |

GPUI 0.2.2's Linux text stack treated this variable font as its default ExtraLight
face in the first probe. The app therefore embeds separate Manrope Regular (400),
SemiBold (600), and Bold (700) faces. These are static instances of that same
source, generated in the Fedora builder with FontTools 4.68.0:

```python
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

for weight, style in [(400, "Regular"), (600, "SemiBold"), (700, "Bold")]:
    font = TTFont("Manrope-Variable.ttf")
    static = instantiateVariableFont(
        font, {"wght": weight}, inplace=False, updateFontNames=True
    )
    static.save(f"Manrope-{style}.ttf")
```

If regeneration is needed, copy `Manrope-Variable.ttf` from the
[brand kit's fonts](../../../docs/branding/crowbaros-brand-kit/fonts/) into this
directory and run there in a Python environment with FontTools 4.68.0
installed. Normal builds use the checked-in static faces and
do not need FontTools.
