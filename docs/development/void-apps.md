# Names and icons for Void's apps

Void's index gives a package's name and one line of text. The name, icon and
categories a person knows an app by are inside the package. The
[Void apps](../../.github/workflows/void-apps.yml) workflow reads them from
every package that has a launcher entry and publishes one archive. It runs
each week and by hand, never on a pull request, and is not part of
`CI passed`. [`void_apps.py`](../../.github/workflows/void_apps.py) does the
work. Base does not ship the archive yet.

## What a run does

1. It reads Void's indexes, main and nonfree, and its file index, which says
   what each package holds. Only packages with a launcher entry are read.
2. It fetches the last archive. A package at the same version keeps its apps
   and icons. When the script changes, everything is read again. An app with
   an icon from another package is read again when that package changes, and
   one with Papirus's icon or none when Papirus changes. An icon that another
   package starts to ship is found only when the app is next read.
3. It reads each of the others as far as its last wanted file, twelve at a
   time. An entry that is a link into a package beside it is followed there.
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
a run fails, nothing is published and the last release stays.

The run's summary has the number of apps and icons, the size, what was read,
the time, each app without an icon, each package that was not read, each that
waits for the file index and each licence nobody has reviewed.

A package that could not be read keeps what the last archive has for it and is
tried again in the next run. So does an icon or an entry whose own package
could not be read, while the rest of its app is new.

Void makes its file index after its packages, so for a package that has just
been updated the index may still list the version before. Such a package waits
in the same way. It does not count as one that could not be read, since a day
of large updates would otherwise stop the run. An app that is new to Void has
nothing to keep and comes in the first run after the index lists it. The job
starts late in the morning, UTC, because the index was made at 06:03 on the day
this was measured.

| Run on 2026-12-25, on a desktop machine | Everything | Nothing changed |
| --- | --- | --- |
| Apps, packages | 1,478 in 1,248 | The same |
| With an icon | 1,436, of which 104 from Papirus | The same |
| Archive | 9.1 MB | The same bytes |
| Read | 9.2 GB | Under 0.01 GB |
| Time | 100 to 260 s | 12 to 28 s |

## The archive

| File | Holds |
| --- | --- |
| `apps.json` | `schema`, the day it was `made`, and `apps`: `package`, `pkgver`, `entry`, `name`, `line`, `categories` and `icon`, which is `null` when there is none |
| `icons/` | One PNG for each app that has an icon |
| `SOURCES.tsv` | For each icon, its package, version, licence, homepage, file and the file's SHA-256 |
| `licenses/` | The licence files of those packages, and the common ones from Void's `base-files` |
| `build.json` | What the next run needs to know which packages changed |

It is compressed with xz, which the Python on every build machine can unpack.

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

## What a package cannot do

Nothing from a package is run or installed. Packages arrive over HTTPS. One up
to 8 MiB is read whole and must match the SHA-256 in the index. A larger one
is left early, so it cannot be checked.

- **Archives.** `zstd` and `xz` run with limits on memory and processor time.
  What they unpack is read as a stream and never written to disk, with limits
  on its size, the number of files, each header and how many a file has, each
  wanted file and all of them together. A header for the whole archive or a
  sparse file, which Void's packages do not have, is refused. Links are followed only through the file index, to files in
  the same package or the package beside it.
- **Pictures.** The script reads a picture's size before any tool does, and
  refuses one over 4,096 pixels. An SVG is refused when it links to another
  file or a style sheet, or has an entity that is long or holds another. Its
  own style may still name a file: `rsvg-convert` opens none for a picture it
  gets on standard input, and a test holds it to that. It and ImageMagick get
  every picture that way, and run with limits on memory, time and file size. What is kept is a square PNG with its picture
  data alone.
- **Text.** Names and lines lose control and formatting characters and are cut
  at 60 and 120 characters. The archive holds only names of a fixed form.

## Running it

It needs `git`, `zstd`, `xz`, `prlimit`, `rsvg-convert` and ImageMagick.

```sh
python3 .github/workflows/void_apps.py build <folder>
python3 .github/workflows/void_apps.py build <folder> --last <archive>
python3 .github/workflows/test_void_apps.py
```

CI runs the tests on every pull request and skips those that draw where the
drawing tools are missing. The job runs them all before it reads anything.

`python3 .github/workflows/void_apps.py pin` checks the last release and
writes its address and SHA-256 to `base/config.json`. Moving to a newer archive
is a pull request with that change.
