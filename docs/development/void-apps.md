# Names and icons for Void's apps

Void's index gives a package's name and one line of text. The name, icon and
categories a person knows an app by are inside the package. The
[Void apps](../../.github/workflows/void-apps.yml) workflow reads them from
every package that has a launcher entry and publishes one archive. It runs
each week and by hand, never on a pull request, and is not part of
`CI passed`. [`void_apps.py`](../../.github/workflows/void_apps.py) does the
work. Base ships [the archive it pins](#in-base).

## What a run does

1. It reads Void's indexes, main and nonfree, and its file index, which says
   what each package holds. Only packages with a launcher entry are read.
2. It fetches the last archive. A package at the same version keeps its apps
   and icons. When the script changes, everything is read again. An app whose
   entry or icon is from another package is read again when that package
   changes, and one with Papirus's icon or none when Papirus changes. An icon
   that another package starts to ship is found only when the app is next read.
3. It reads each of the others as far as its last wanted file, twelve at a
   time. An entry that is a link into a package beside it is followed there. A
   package with one that leads nowhere is read again in every run, and the
   summary names it each time.
4. It keeps the entries the launcher would show, those in folders below
   `applications` too. `entry` is the name a launcher has for such a file:
   its path there, with each `/` turned into `-`.
5. It draws each icon at 96 pixels, from the file `Icon=` names, in the
   launcher's order. After that come other places in the package, a package
   built from the same source or needed by this one, and Void's
   `papirus-icon-theme`. An icon made only for a dark or a light background is
   not used. An app with none of these has no icon.
6. It refuses its own result when that has under 1,000 apps, under 95% of the
   last archive's apps or icons, icons for under 80% of its apps, more than
   15 packages it could not read, or a size over 16 MiB. It reads the finished
   archive back before keeping it.

A second job, the only one that can write, makes a release named
`void-apps-<date>-<run>`, marked as a pre-release. It checks out no code. When
a run fails, or finds just what the last archive has, nothing is published and
the last release stays.

A run that cannot fetch or read the last archive fails, since it could not
tell what was lost. This also happens when the archive's layout changes. To go
on without that archive, start the workflow by hand with `fresh`. The checks
against it are then off, and the summary says so.

The run's summary has the number of apps and icons, the size, what was read
and the time. It then names:

- each app the last archive has and this one does not, with the reason
- each package that was not read, and each that waits for the file index
- each entry that was read and could not be used
- each licence nobody has reviewed, and each icon whose licence has no text here
- each app without an icon

A package that could not be read keeps what the last archive has for it and is
tried again in the next run. So does an icon or an entry whose own package
could not be read, while the rest of its app is new.

Void makes its file index after its packages, so for a package that has just
been updated the index may still list the version before. Such a package waits
in the same way. So does an app that may need an entry or an icon from it. For
Papirus that is every app without an icon of its own. When the index lists
nothing at all for a package that gave an app its entry or icon, the app waits
for one run. A waiting package does not count as one that could not be read,
since a day of large updates would otherwise stop the run. An app that is new to
Void has nothing to keep and comes in the first run after the index lists it.
The job starts late in the morning, UTC, because the index was made at 06:03 on
the day this was measured.

| Run on 2026-12-25, on a desktop machine | Everything | Nothing changed |
| --- | --- | --- |
| Apps, packages | 1,478 in 1,248 | The same |
| With an icon | 1,436, of which 104 from Papirus | The same |
| Archive | 9.1 MB | None, as nothing is new |
| Read | 9.3 GB | Under 0.01 GB |
| Time | 90 to 260 s | 9 to 28 s |

## The archive

| File | Holds |
| --- | --- |
| `apps.json` | `schema`, the day it was `made`, and `apps`: `package`, `pkgver`, `entry`, `name`, `line`, `categories` and `icon`, which is `null` when there is none |
| `icons/` | One PNG for each app that has an icon |
| `SOURCES.tsv` | For each icon, its package, version, licence, homepage, file and the file's SHA-256 |
| `licenses/` | The licence files for those packages, and the common ones from Void's `base-files` |
| `build.json` | Each package that was read, and the others its apps came from, so the next run knows what changed |

It is compressed with xz, which the Python on every build machine can unpack.

## In Base

[`base/config.json`](../../base/config.json) pins one archive by its SHA-256
(`void_apps_url`, `void_apps_sha256`). The image has it in
`/usr/share/crowbaros/void-apps/`, all but `build.json`, which only the next run
needs. That is 12 MB in 1,690 files, and a 9 MB download for the build. A live
apply of the `void-apps` layer replaces the folder whole. No program on the
machine fetches a newer archive.

`crowbar_actions::vendor_apps::catalog::void_apps` reads `apps.json`, and
`software search` and `software show` take
[the names, lines, categories and icon paths](../../libs/crowbar-actions/README.md#searching-and-showing-packages)
from it. A file that is missing, larger than 1 MiB, broken or of another
`schema` gives no names, and packages then show as Void's index has them. So
does a package that came to Void after the archive was made. A row with a bad
name, line, category, launcher entry or package is passed over. A character that
draws nothing or turns the text round it is bad in each of them, and the job
leaves such characters out of what it writes. An icon whose file name has one,
starts with a dot or does not end in `.png` counts as none. Nothing opens an
icon here: who draws one gets its path.

[Software](../../apps/software/README.md) searches these names in memory and draws
the icons. An app of the catalog keeps the catalog's name and icon, and a package it
[stands for](../../apps/software/README.md) has no row of its own.

An app of the catalog that is one of Void's packages, and has no icon beside its
recipe, is shown with `icons/<package>.png`, of the first package its recipe names.
The job gives that name to the first of a package's apps, by the name of its
launcher entry, and any other of its apps gets `<package>--<entry>.png`.
So a new archive can give that file to another of its apps. A build of the image, and a
live apply, refuse an archive in which it is not of the entry the recipe names.

A package with one app is known by that app, whatever either is called. Most
often that is right, as "Passwords and Keys" is for `seahorse`. It can also be a
small part of the package: the only app of `nvidia`, the graphics driver, is
"NVIDIA X Server Settings", and that of `budgie-desktop` is "Budgie Screenshot".
No rule on names tells the two apart. Two packages can share an app's name too,
as `firefox` and `firefox-esr` do. So an app's name is shown together with its
package's name, an install or removal says what the package is from its
description in Void's index, and commands take the package's name.

A package may hold several apps. It is known by the one whose name or launcher
entry is the package's own, then by one whose name begins the package's, as
Emacs does for `emacs-gtk3`. Where no app does, as in the 40 games of `puzzles`,
the package is a collection and keeps its own name. That is so for 27 packages of
this archive.

## Licences

An icon is taken only from a package outside `nonfree` whose every licence is
in the script's `FREE` list, or in `REVIEWED` for that package. `REVIEWED`
holds the licences with no standard name that a person read, and `REFUSED`
those that do not allow it, each with the reason. A name such as
`custom:other` says nothing about the next package that uses it, so a review
counts for its own package alone.

When the summary lists a licence to review, read it in the package or its
source, and add it to one of the two lists. Until then the app has Papirus's
icon of that name, or none. Papirus is GPL-3.0-or-later.

A package with no licence file of its own gets those of a package built from
the same source, or of one it needs that has the same homepage and licence. The
summary lists the icons that still have only a licence's name, under "Licences
with no text". A package with any licence file is taken to have all it needs.

A licence for a picture gives no right to the trademark it may show.

## What a package cannot do

Nothing from a package is run or installed. Packages arrive over HTTPS. One up
to 8 MiB is read whole and must match the SHA-256 in the index. A larger one
is left early, so it cannot be checked. Neither is read past the size in the
index, or for more than ten minutes.

A package that asks for more than these limits counts as one that could not be
read. It keeps what it had, and the run goes on.

- **Archives.** `zstd` and `xz` run with limits on memory and processor time.
  What they unpack is read as a stream and never written to disk, with limits
  on its size, the number of files, each header and how many a file has, each
  wanted file and all of them together. A header for the whole archive or a
  sparse file, which Void's packages do not have, is refused. A package may
  have 100 launcher entries, 2,000 icons and licence files, and 2 MiB of
  licences. Links are followed only through the file index, to files in the
  same package or the package beside it.
- **Pictures.** The script reads a picture's size before any tool does, and
  refuses one over 4,096 pixels. An SVG is refused when it links to another
  file or a style sheet, holds another SVG, has a document type from anywhere
  but the W3C, or has an entity that is long or holds another. Some real icons
  name the W3C's type, and `rsvg-convert` does not fetch it. An SVG's own
  style may still name a file: `rsvg-convert` opens none for a picture it gets
  on standard input, and a test holds it to that. It and ImageMagick get every
  picture that way, and run with limits on memory, time and file size. All the
  pictures of one package may take two minutes. What is kept is a square PNG
  with its picture data alone.
- **Text.** Names and lines lose control and formatting characters and are cut
  at 60 and 120 characters. The archive holds only names of a fixed form. A
  package whose name or version has another form counts as one that could not be
  read. A file whose path is long or has a control character is passed over.
  GitHub takes no commands from what the build prints.

## Running it

It needs `git`, `zstd`, `xz`, `prlimit`, `rsvg-convert` and ImageMagick.

```sh
python3 .github/workflows/void_apps.py build <folder>
python3 .github/workflows/void_apps.py build <folder> --last <archive>
python3 .github/workflows/void_apps.py build <folder> --fresh
python3 .github/workflows/test_void_apps.py
```

CI runs the tests on every pull request and skips those that draw where the
drawing tools are missing. The job runs them all before it reads anything.

`python3 .github/workflows/void_apps.py pin` checks the last release and
writes its address and SHA-256 to `base/config.json`. Moving to a newer archive
is a pull request with that change.
