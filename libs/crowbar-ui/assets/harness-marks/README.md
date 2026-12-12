# Harness marks

Each mark is its owner's trademark, shown only to say which harness a thread or a setting is about. The path data is each harness's published mark, unchanged, in a square `viewBox` so an app can draw it at any square size.

Each SVG is one fill, `black`, which the app replaces with the mark's own colour from `src/harness_marks.rs`. A lighter part is that fill at a quarter of its strength.

| File | Harness | Colour |
| --- | --- | --- |
| `claude-code.svg` | Claude Code | Claude's orange, `#d97757` |
| `opencode.svg` | OpenCode | ink: `#211e1e` on a light theme, `#f1ecec` on a dark one |
| `codex.svg` | Codex | OpenAI's black, white on a dark theme |
| `grok-build.svg` | Grok Build | ink: `#0f0f0f`, `#f5f5f5` |
| `kiro.svg` | Kiro | `#9046ff`; the ghost is a hole in the tile |
| `muse.svg` | Muse Code | `#0081fb`, one fill for its blue gradients |
| `pi.svg` | Pi | ink: `#0f0f0f`, `#f5f5f5` |
| `fx.svg` | fx | ink: `#0f0f0f`, `#f5f5f5` |
| `acp-registry.svg` | ACP Registry | black, white on a dark theme |
| `antigravity.png` | Antigravity | its own colours: a 128×128 picture, the only mark that is not one fill |

Lever Settings and the drawer show the marks for Antigravity, Claude Code, Codex and OpenCode. A generic Agent Client Protocol command keeps the letters ACP. When two instances share a mark, a dot in each instance's accent tells them apart.
