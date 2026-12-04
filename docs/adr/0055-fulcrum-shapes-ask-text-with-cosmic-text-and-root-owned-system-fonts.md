# Fulcrum shapes ask text with cosmic-text and root-owned system fonts

**Status:** accepted on December 4, 2026, by Jim Martin. It settles Fulcrum's text-shaping crate and system font set, which [ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md) left to the ask slice ([#565](https://github.com/crowbaros/crowbaros/issues/565)), while preserving [ADR 0028](0028-the-compositor-is-written-from-the-ground-up.md)'s guard on the C libraries Fulcrum links.

Under ADR 0054, Fulcrum draws every ask itself from system-owned fonts that only root may write, never trusting text drawn by the shell or any client and never reading fonts from the person's home. Fulcrum's binary guard (`compositor/tests/suite/linked.rs`) also limits its `DT_NEEDED` libraries to the C runtime plus EGL, GLES, GBM, libinput, and libxkbcommon. An ask card can display arbitrary UTF-8 package names, paths, and `argv` arguments, so it needs proper shaping, line wrapping, and fallback glyphs rather than ASCII-only glyph blitting.

## The decision

- **Pure-Rust text shaping and rasterization via `cosmic-text`.** `crowbar-compositor` depends on `cosmic-text` with `default-features = false` and features `["std", "swash"]` — explicitly omitting its `fontconfig` feature. `cosmic-text` brings `rustybuzz` (OpenType shaping), `swash` (hinted antialiased rasterization), `unicode-bidi`, `unicode-linebreak`, and `fontdb` in pure Rust with MIT / Apache-2.0 licensing and zero additional C shared libraries.
- **Root-owned system font set.** Fulcrum loads fonts exclusively from fixed system paths owned by root and writable by neither group nor others:
  - Base's CrowbarOS font directory (`/usr/share/fonts/crowbaros/`): `Manrope-Regular.ttf`, `Manrope-SemiBold.ttf`, `Manrope-Bold.ttf`, and `IBMPlexMono-Regular.ttf` (already installed `0644 root:root` by `base/host/image.sh`, matching `DESIGN.md`'s Human Type Rule).
  - System DejaVu fallback fonts (`/usr/share/fonts/TTF/` on Base via `dejavu-fonts-ttf`, and `/usr/share/fonts/truetype/dejavu/` on Debian/Ubuntu development hosts): `DejaVuSans.ttf`, `DejaVuSans-Bold.ttf`, `DejaVuSansMono.ttf`, and `DejaVuSansMono-Bold.ttf`, supplying wide Unicode coverage for non-Latin scripts and symbols in command arguments.
  - On a development host that has neither set, and never on Base, a short fixed list of common system fonts (Noto Sans, Liberation, and Adwaita, under `/usr/share/fonts/`), so Fulcrum's suite can draw an ask there. Each file passes the same check.
- **No font, no ask.** If no font passes the check, Fulcrum answers every ask `no` with the reason `no-trusted-fonts` and says so in its log as it starts. It never shows a card whose act the person cannot read.
- **No fontconfig, no user paths, strict file verification.** Fulcrum never calls `fontdb::Database::load_system_fonts()`, never reads `HOME`, `XDG_DATA_HOME`, or `FONTCONFIG_*`, and never parses client buffers for ask text. Before loading any font file, Fulcrum walks each directory component from `/` with `O_DIRECTORY | O_NOFOLLOW` and checks `fstat` on every ancestor directory and on the opened regular file: `uid == 0`, `(mode & 0o022) == 0`, and bounded file size (at most 16 MiB). Verified bytes are loaded directly into `fontdb::Database`.
- **Unthemed trusted surface.** The ask card uses fixed high-contrast colors that `set_theme` cannot change (`DESIGN.md`), and visibly escapes control characters, Unicode bidirectional controls, line and paragraph separators, and characters that draw nothing (soft hyphen, zero-width and tag characters) before shaping, so untrusted arguments cannot hide text, reorder it, or forge a line in an ask.

## Considered Options

- **`swash` alone with an in-tree line wrapper.** Rejected: smaller dependency tree, but requires maintaining custom multi-face fallback, line breaking, and BiDi layout in Fulcrum where bugs in rendering arbitrary `argv` strings become security risks.
- **`cosmic-text` loading only `dejavu-fonts-ttf`.** Rejected: Manrope and IBM Plex Mono are already installed root-owned in Base, match CrowbarOS's typography, and remain visually distinct from apps through the ask card's unthemed authority styling rather than degrading legibility.
- **Simple rasterizers without OpenType shaping (`ab_glyph`, `fontdue`).** Rejected: lack shaping, combining marks, BiDi, and script fallback, which can drop or misrender characters in privileged command arguments.
- **System C text stacks (FreeType, HarfBuzz, Fontconfig, Pango).** Rejected: would violate ADR 0028's linked-library guard, widen Fulcrum's C attack surface, and pull Fontconfig's user-directory discovery into the trusted compositor.

## Consequences

- `compositor/Cargo.toml` and `compositor/Cargo.lock` gain `cosmic-text` (with `fontconfig` disabled) and its pure-Rust dependencies; `compositor/tests/suite/linked.rs` stays unchanged with zero new `DT_NEEDED` C libraries and zero Smithay crates.
- `.github/workflows/compositor.yml` installs `fonts-dejavu-core` on the runner, and takes group and other write off `/usr/share` and its fonts, which GitHub's runner image leaves writable by anyone, so Fulcrum's ask rendering tests run against real root-owned system fonts in CI without installing C text libraries.
- Future trusted surfaces drawn by Fulcrum (thread asks in #566, YOLO and root-allowance asks in #569) reuse the same `TrustedFonts` loader and text-shaping pipeline.
