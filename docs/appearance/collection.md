# Collection review

[Appearance](README.md) · [Art direction](design.md#the-collection) · [Nullkeel](nullkeel.md)

A fresh Base installation offers **46 choices in 17 families, with 59
wallpapers**. Open the top-bar palette button or Theme Studio to select
one without a network. [Nullkeel](nullkeel.md) supplies six choices,
including Warm Paper, and seven images. [High Contrast](nullkeel.md#high-contrast)
adds a dark and a light choice and a solid white background. The other
[15 families](../../libs/crowbar-theme/collection/) supply 38 palettes and
51 images. Every variant is listed as a theme of its own, dark or light.

Each link below leads to a family's color mapping, art sources, full file
inventory and review notes. The first variant listed is the default.
**Human visual approval remains open for every row.** The review covers
static artwork and measured colors. Live desktop, high-DPI display and
physical daylight and low-light comparisons remain open.

## Original families

CrowbarOS contributors authored both palettes, five images per family and
the renderers under the [project MIT license](../../LICENSE). Include its
copyright and permission notice with copies. Each row counts the manifest
and five WebPs, shared across both variants.

| Family and release | First choice and picture | Other choice and picture | Bytes |
| --- | --- | --- | ---: |
| [Afterglow](../../libs/crowbar-theme/collection/afterglow/README.md) 1.0.1 | Dark · Last Light | Daylight · Salt | 406,236 |
| [Dusk](../../libs/crowbar-theme/collection/dusk/README.md) 1.0.0 | Dark · Lilac Exchange | Daylight · Rooftop Choir | 1,126,869 |
| [Ember](../../libs/crowbar-theme/collection/ember/README.md) 1.0.0 | Dark · Open Vein | Daylight · Ash Isle | 1,394,072 |
| [Evergreen](../../libs/crowbar-theme/collection/evergreen/README.md) 1.0.1 | Dark · Cloudbreak | Daylight · Stillwater | 1,936,327 |
| [Glacier](../../libs/crowbar-theme/collection/glacier/README.md) 1.0.1 | Dark · Soundings | Daylight · First Light | 1,707,623 |
| [Graphite](../../libs/crowbar-theme/collection/graphite/README.md) 1.0.1 | Dark · Lightwell | Daylight · Quarry | 1,196,465 |
| [Porcelain](../../libs/crowbar-theme/collection/porcelain/README.md) 1.0.1 | Daylight · Sunlit Clay | Dark · Inlay | 1,335,838 |

The seven bundles total 9,103,430 bytes. One shared 1,079-byte notice
brings the total to **9,104,509 bytes**. The shell can
[draw these 35 originals at each output's physical size](../../libs/crowbar-theme/README.md#procedural-wallpaper)
after verifying the installed artwork. The WebP supplies the immediate
picture and stays available if rendering cannot finish.

## Community families

Each CrowbarOS adaptation is version 1.0.0. The source column identifies
the upstream palette or editor release. The linked guides distinguish
authored values from CrowbarOS desktop and terminal roles. The two default
pictures in each row follow dark and light tones respectively. Every
variant offers both works. CrowbarOS contributors drew all 16 images
from code and licensed them under MIT.

| Family | Source | Variants | Dark and light pictures | Required MIT notices | Bytes including notices |
| --- | --- | --- | --- | --- | ---: |
| [Catppuccin](../../libs/crowbar-theme/collection/catppuccin/README.md) | Catppuccin Org, palette 1.8.0 | Mocha, Macchiato, Frappé, Latte | Last Pour, First Pour | Both files in `notices/` | 370,212 |
| [Tokyo Night](../../libs/crowbar-theme/collection/tokyo-night/README.md) | Enkia, VS Code 1.1.2 | Night, Storm, Light | Last Local, First Local | `LICENSE-Enkia.txt` and `LICENSE-CrowbarOS.txt` | 686,794 |
| [Nord](../../libs/crowbar-theme/collection/nord/README.md) | Sven Greb, Nord `1cef7160` and Alacritty `9949642f` | Dark, Light | Long Night, Short Day | `NOTICES` | 370,999 |
| [Gruvbox](../../libs/crowbar-theme/collection/gruvbox/README.md) | Pavel Pertsev, Vim 3.0.1-rc.0 | Dark and Light, each in medium, hard and soft contrast | Hearth, Bracken | `NOTICES.txt` | 336,806 |
| [Rosé Pine](../../libs/crowbar-theme/collection/rose-pine/README.md) | Rosé Pine, palette 4.0.1 and Foot `4c897dda` | Main, Moon, Dawn | Alpine Nocturne, First Bloom | `NOTICES` | 419,860 |
| [Dracula](../../libs/crowbar-theme/collection/dracula/README.md) | Zeno Rocha and Lucas de França, Cursor 1.0.1 | Dracula Classic, Alucard Classic | Moonrise, First Bell | `NOTICES.txt` | 504,375 |
| [One Dark](../../libs/crowbar-theme/collection/one-dark/README.md) | simurai and Atom contributors, syntax packages 1.8.4 | One Dark, One Light | Nightside, Dayside | `LICENSES.txt` | 242,239 |
| [Solarized](../../libs/crowbar-theme/collection/solarized/README.md) | Ethan Schoonover, 1.0.0beta2 and Xresources `025ceddb` | Dark, Light | Totality, Photosphere | `NOTICES` | 354,507 |

Nord Light interprets the upstream guidance for bright rooms. The other
seven use published light palettes. Nord's two MIT revisions supply the
colors. Dracula uses only its open-source designs. Gruvbox includes the
author's declarations and the MIT terms because its release has no
separate license file. No third-party wallpaper or font is required.

The eight bundles total **3,285,792 bytes**, including 19,958 bytes of
notices. The fifteen families together occupy **12,390,301 bytes** before
compression and filesystem overhead. This counts each manifest and
referenced image once and includes the notices above. It excludes
Nullkeel, authoring tools, native code, caches and any files outside
these bundles. Community artwork has static WebPs only.

## Offline installation

[Base](../../base/host/image.sh) copies six Nullkeel folders under
`/usr/share/crowbaros/themes/`. Its [installer](../../base/host/install-originals.sh)
places the fifteen v2 families in `collection/` under that directory.
It keeps community notices beside each manifest at the relative paths
above. The shared project notice and both SIL Open Font License 1.1
notices live in `/usr/share/licenses/crowbaros/`.

The count below records the assets staged for the original collection review.
For the current desktop symbols see the [interface icon catalog](../../libs/crowbar-ui/assets/icons/README.md).

| Installed assets | Files | Logical bytes |
| --- | ---: | ---: |
| [Nullkeel](nullkeel.md#offline-assets-and-terms) manifests, four PNGs and three shared shell wallpapers | 13 | 9,169,623 |
| [High Contrast](nullkeel.md#high-contrast) manifests and two solid PNGs | 4 | 16,377 |
| Seven original families and `themes.LICENSE` | 43 | 9,104,509 |
| Eight community families and their notices | 34 | 3,285,792 |
| [Manrope and IBM Plex Mono](../../libs/crowbar-ui/fonts/) plus both OFL notices | 6 | 436,774 |
| [Shell mark](../../apps/shell/assets/README.md) and [Files icon](https://github.com/crowbaros/crowbaros/blob/5f8f522c51e047b070613e940ed3ff2c6a7ca373/apps/files/packaging/com.crowbaros.Files.svg) | 2 | 1,398 |
| **Total** | **102** | **22,014,473** |

The installation adds **3,313,698 bytes** to the 18,700,775-byte set
with Nullkeel, seven original families and four standalone community
manifests. The eight bundles, High Contrast and 8,750 bytes of font notices
replace 3,263 bytes of standalone manifests. These figures count files staged
in a temporary install tree. They exclude executables, filesystem
overhead, compression, caches and Void packages. The size of a built
Base image remains unmeasured.

The shell embeds 56 original SVG controls (15,299 source bytes), three
versions of the mark and two horizontal logos. The table counts the
standalone 64 px mark once. The controls and Files icon use the
[project license](../../LICENSE). The [brand kit](../branding/crowbaros-brand-kit/README.txt)
does not grant general redistribution rights for the marks or wallpaper
masters. Review those rights before publishing a pack.

Base installs Manrope Regular, SemiBold and Bold and IBM Plex Mono
Regular. Native apps also embed IBM Plex Mono SemiBold and Bold inside
their executables. [GPUI registers all six faces](../../libs/crowbar-ui/src/lib.rs)
independently and can use local fallback fonts such as DejaVu Sans.
[Base](../../base/config.json) includes DejaVu and supplies Vanilla-DMZ
at startup. The [app environment](../../base/person/src/app_environment.rs)
also sets Vanilla-DMZ at 24 px for apps that draw their own XCursor.
The desktop and apps that request a standard pointer shape use the
[bundled cursor families](../../libs/crowbar-ui/assets/cursors/README.md).
No extra pack is needed. Additional large artwork sets and fonts are
[planned optional downloads](https://github.com/crowbaros/crowbaros/issues/897).
There is no pack downloader in this catalog.

If a picture is missing, the [store](../../libs/crowbar-theme/src/store/collection.rs)
skips it. If a family has no available pictures, its colors remain
selectable. If a family manifest is unavailable, Catppuccin Mocha, Tokyo
Night, Nord and Gruvbox Dark have embedded copies with the same reviewed
colors and shared shell PNGs. Each appears only once. An edited theme
keeps its ID and takes the place of the original. Only the seven original families have
native renderers.

Run `python3 -m unittest discover -s base -p test_void_base.py -k DesktopArtwork`
to stage the manifests, artwork and notices in a temporary directory.
The [catalog tests](../../libs/crowbar-theme/tests/families/installed.rs) check
names, IDs, missing artwork, fallbacks and each wallpaper cycle. The
[font tests](../../libs/crowbar-ui/src/typography/tests.rs) exercise
GPUI with only one bundled face available at a time.

## Readability

Run `cargo test --locked --all-features -p crowbar-theme` from the repository
root. The family tests open local bundles with their pictures. The
[collection tests](../../libs/crowbar-theme/tests/collection.rs) also open
all 38 palettes on their solid canvases without art. Each passes the
[70 shared checks](../../libs/crowbar-theme/src/review/mod.rs), including
all ANSI slots, control boundaries and focus. Reduced motion presents the
final state immediately.

Selected rows tint the canvas, panel or raised surface with the focus
color. The Daylight variants use deeper warning ink in Afterglow, Evergreen,
Glacier and Graphite, deeper error ink in Evergreen, Glacier, Graphite and
Porcelain, and deeper success ink in Graphite. These roles also color
numbers and strings. Terminal inks have their own assignments.

| Extra text checks across all 38 palettes | Lowest contrast, rounded down | Where |
| --- | ---: | --- |
| Syntax and status on selected rows | 4.509:1 | Porcelain Daylight, numbers and warnings |
| Focused Delete button | 4.738:1 | Catppuccin Latte |
| Hovered destructive menu item | 4.934:1 | Dusk Dark |

Every variant can serve as a pinned parent of an MIT palette with no extra
credit line. Flattening that child keeps the parent ID, release, variant,
author, credits and license within the 128-character limit. Additional
credits can exceed the limit. [Portable export](theme-spec.md#portable-folders)
uses the [collection credits and notices](../../libs/crowbar-theme/src/validation/notices.rs)
compiled into the theme library. It writes the project license for an
original and the listed notice files for a community palette. Saving a
duplicate as a personal theme keeps the source credit. An export of
that theme can include the same notices after the original leaves the
catalog. Keep the notice files with the exported folder and verify rights
to all the work you distribute.

## Crops and open review

Centered 16:9, 9:16 and 32:9 crops show where the edges matter. Portrait
keeps the fox, the ringed planet and Tokyo Night's cab, but trims the
ferns, outer rings and station clock. The cup stays in both café scenes.
The portrait crop loses most of Rosé Pine's flowering branch. Ultrawide
keeps Ember's glowing seam and the sun in Ash Isle, and cuts into the
top of Glacier's iceberg and Graphite's circular opening. A centered
window can cover the main subject. The abstract studies keep their shapes
visible around the edges.

Review these compromises against the bar, dock, windows and trusted
surfaces during the [requested live review](design.md#review-a-release).
The separate [Nullkeel inventory](nullkeel.md#offline-assets-and-terms)
covers the brand kit and its restrictions on redistribution.
