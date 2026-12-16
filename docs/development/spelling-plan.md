# Spelling as the person types

**Development plan** · [Tracker #1217](https://github.com/crowbaros/crowbaros/issues/1217) · [All spelling issues](https://github.com/crowbaros/crowbaros/issues?q=is%3Aissue%20label%3Aspelling)

CrowbarOS notices spelling mistakes quietly. The person decides whether
to correct them.

In the Agent drawer, type `$review the instalation notes in README.md`.
Only **instalation** gets a squiggle. Right-click it and choose
**installation**, or leave it alone and send the message. Checking works
offline on a fresh installation, even without a harness.

## Where to check

A field opts in when its purpose is writing. New fields start with checking
off. The person has one switch, **Studio Settings → Input → Check spelling
as I type**, on by default. Turning it off clears marks and spelling menu
items everywhere immediately. Turning it back on checks open work again.

| Surface | Check | Leave alone |
| --- | --- | --- |
| Agent drawer | Unsent messages, custom answers and thread titles while editing | Replies, unaccepted suggestions, project names, filters, attachments and structured input |
| Quotes | The person's comment, from the drawer or the desktop | Quoted text and images |
| Editor | Untitled documents, `.txt`, `.md`, `.markdown` and prose names such as `README` | Preview, find and replace fields, code, configuration and unknown formats |
| Screenshots | The label being edited | Finished labels, the underlying picture and exported pixels |

Keep the launcher, searches, file and folder names, paths, technical
settings, Calculator, terminals, passwords and other secrets out. Masked
fields never reach the checker. Other programs handle their own spelling.

[Editor](../../apps/editor/README.md#spelling) checks untitled documents
and `.txt` as plain text. It treats `.md`, `.markdown`, `README`, `CHANGELOG`,
`CONTRIBUTING`, `AUTHORS`, `NEWS` and `LICENSE` as Markdown for spelling.
Names are case-insensitive. Save as reevaluates eligibility. Unknown
formats use plain text for display and stay out of checking. In Markdown,
the scanner includes link labels and skips destinations and code blocks.

In mixed text skip paths, URLs, email addresses, commands, flags,
`camelCase`, `snake_case` and other recognizable identifiers. In the
drawer respect command, skill and file references while checking the
surrounding sentence. Leave ambiguous technical fragments alone. Keep
apostrophes in contractions and preserve punctuation around a correction.

## While writing

1. Check a word when the person types a space or punctuation that ends it,
   or moves away. Hide the mark while they edit that word. Wait for an
   input method to finish composing. Check opened, pasted and restored
   text in the background.
2. Use a thin red squiggle legible in the active theme. Expose the
   misspelling and available actions to accessibility clients. Keep the
   text, selection and layout intact. No popups, sounds or counters.
3. Right-click a word, or put the caret on it and press **Shift+F10** or
   **Menu**. Above the usual editing commands, show up to five distinct
   suggestions, best first, then **Ignore** and **Add to Dictionary**.
   Keep those actions available even without a suggestion. A personally
   learned word offers **Remove from Dictionary**.
4. Arrow keys move through the menu. Enter chooses and Escape dismisses.
   Neither key reaches the underlying field while the menu handles it.
   Replace just that occurrence in one undo step. Without the menu,
   sending, saving and ordinary shortcuts always work, even with pending
   checks or marked words.

In the [screenshot editor](../../apps/shell/src/screenshot/input.rs),
right-click inside the active field opens the menu. Outside it, right-click
still cancels the label. Draw spelling marks in the editing interface only.

## Which words to remember

| Source | Lifetime and effect |
| --- | --- |
| US English | Base installs one shared Hunspell dictionary pair with its notices. |
| CrowbarOS vocabulary | A short, reviewed list in the repository covers names such as CrowbarOS, Fulcrum, Lever, Hone, GPUI, Wayland, XBPS and runit. |
| Add to Dictionary | Save the word once for the person. Refresh every participating app, including open documents. Remove from Dictionary reverses that choice. |
| Ignore | Suppress the word throughout this document or draft in memory. Keep it across tab and thread switches and hiding the drawer. Forget it on close, send, discard or completion of the edit. |

Accept ordinary case variants. Retain the preferred spelling for suggestions.
Both supplemental lists contribute suggestions. After adding `Omarchy`,
`Omachry` should suggest it. Ignore never teaches a word. Keep an answer's
exceptions separate from the draft set aside while answering.

Learn only on an explicit request. Repetition, clipboard contents, opened
files and conversations never populate the dictionary. There is no
autocorrection, grammar or punctuation advice, prediction, cloud sync,
automatic language detection, per-app switch or dictionary management page.

## How the pieces fit

**Dictionary and engine.** Base installs the [verified dictionary and
notices](../../base/README.md#offline-spelling). The [English engine](#the-english-engine)
reads the pinned Hunspell data locally. The [qualification trials](#dictionary-qualification)
record the measurements and licensing constraints behind that choice.

**Shared checks.** A headless Rust library finds eligible words, checks
them and ranks guesses. Load dictionary data on demand once per process.
Share field behavior through [crowbar-ui](../../libs/crowbar-ui/README.md).
The [composer](../../apps/shell/src/composer.rs) uses the shared text buffer,
single-line fields use TextInput and Editor uses gpui-component's EditorState.
All three share the editing menu. The app that owns the text checks it
without a service, Fulcrum input access or a call to Lever.

**Responsive editing.** Editor opens files up to 32 MiB. A worker tracks
the context at line boundaries, scanning earlier lines when necessary to
tell whether the visible text is prose. It prioritizes visible words and
works in batches of up to 256 lines or 64 KiB. For a longer physical line
it checks only complete words within the first 64 KiB. Markup past that
point can affect the interpretation of later lines. An edit invalidates
the changed lines and the following text until the context agrees again.
The worker can resume a settled tab when its text, format and dictionary
are still current. Fields request guesses only on opening the menu and
discard results for an old field, revision or dictionary.

**Persistent choices.** Follow the [action layer](../architecture.md#the-action-layer)
for the switch and explicit additions and removals. The UI, the
`crowbar` command and the Agent on request use the same actions. Keep
drafts, Ignore and routine checks local. Use private, bounded storage and
atomic updates under the person's account. The shell reaches that state
through the [launcher service](../architecture.md#who-a-program-is).
Editor and the launcher subscribe to changes with inotify. The shell
receives a fresh snapshot on reconnect. A disabled snapshot carries no
words. The approval card shows the requested word while waiting. Saved
action and request details omit it. A word the person types in a message
remains part of that message.

If the dictionary fails to load, fields skip checking and retry on a
later edit. Only the Input switch reports unavailability. Refresh there
retries the check without changing the preference. A failed personal
update leaves the last saved words intact and the menu offers a retry.

## Dictionary qualification

[Base's pins and redistribution terms](../../base/README.md#offline-spelling)
identify the exact pair. The 49,568 entries and their affixes load in
[Spellbook 0.4.2](https://docs.rs/spellbook/0.4.2/spellbook/). It accepted
`installation`, `notes`, `writing`, `organizing`, `don't` and `don’t`.
Its first suggestion was `installation` for `instalation`, `the` for `teh`,
`receive` for `recieve`, `separate` for `seperate` and `definitely` for
`definately`. For `speling` it ranked `spieling` above `spelling`.

For a repeatable comparison, build a release binary and run it in 25 fresh
processes with the files in the OS cache. Time reading both UTF-8 files
and calling `Dictionary::new`. Compare Linux `VmRSS` before reading and
after dropping the two source strings. The median load took 6.7 ms
(6.2–7.5 ms) and the median resident increase was 2,364 KiB. Single
`suggest` calls for the examples took about 5–20 ms. These local
measurements vary with load. Ask for suggestions off the UI
thread and only when the menu opens.

The parser rejected empty input, a nonnumeric entry count and an incomplete
affix group. It accepted a single entry with a header declaring 12,345.
At runtime the engine must verify the files against the build pins before
parsing them. Upstream considers the API
alpha. Pin the version if selected. MPL-2.0 requires preserving notices and
making the covered source and any changes to those files available to
recipients of binaries. Use would need explicit review of a crate-specific
license exception. The data has its own terms.

Spellbook is technically suitable for this verified pair with a pinned
version, independent integrity checks and tests for ranking. Its alpha
API and occasional weak first choice make it important to keep the app
interface and final ranking in CrowbarOS. The English engine keeps the
workspace license policy intact.

An alternative, [ZSpell 0.5.5](https://docs.rs/zspell/0.5.5/zspell/) (Apache-2.0),
loaded the same pair and recognized the same examples after converting
curly apostrophes to straight ones. In the same 25-process test using
`zspell::builder().config_str(&aff).dict_str(&dic).build()`, the median
load took 76.4 ms (71.5–91.0 ms) and the median resident increase was
45,140 KiB. Its suggestion API is unstable and disabled by default.
An index of the forms generated by this pair's prefix
and suffix rules can also support local edit-distance ranking across all
three vocabularies.

## The English engine

[`crowbar-spelling`](../../libs/crowbar-spelling/README.md) expands
the verified English entries once into a case-insensitive index. It
reads the prefix and suffix flags, conditions and cross-product rules
used by this pair. It handles the apostrophe conversion and keeps
`NOSUGGEST` entries out of corrections. Numeric ordinal compounds are
outside the scanner's word grammar. Suggestions use bounded edit distance
across English, CrowbarOS and learned words. The engine does not use
Hunspell's phonetic replacement table or generate multiword corrections.

This narrow parser depends on the pinned data. The loader bounds reads
and checks all three input files against Base's build pins before parsing.
Requalify the rules and ranking with each dictionary refresh. A change of
language or dictionary format needs a separate evaluation.

A local release probe timed loading, verification and expansion in
25 fresh processes with the files in the OS cache. The median was 68.8 ms
(47.6–117.1 ms) and the median resident increase was 15,184 KiB using
the `VmRSS` method above. The index contained 121,258 distinct keys
including the reviewed names. Spellbook accepted every generated English
form tested outside the project list. The first choices for `instalation`,
`teh`, `recieve`, `seperate`, `speling` and `definately` were `installation`,
`the`, `receive`, `separate`, `spelling` and `definitely`. For those six
words, the per-word medians across the 25 runs ranged from 9.6 to
21.4 ms. Times vary with system load. Ambiguous words can still rank
poorly, for example `wired` before `weird` for `wierd`.

Expansion costs more time and memory at first use than Spellbook.
It gives the three vocabularies one ranking policy with existing
workspace dependencies. A normal lookup never walks the suggestion
candidates. The parser and ranking belong to CrowbarOS to maintain.

### Verifying a dictionary refresh

Stage `en_US.aff`, `en_US.dic` and the reviewed `crowbaros.txt` together.
Set `SPELLING_DATA_DIR` to the absolute path of that directory, or
leave it unset on a system with those files installed by Base. Run
`cargo test --locked -p crowbar-spelling tests::pinned_english -- --ignored --exact`
from the workspace. The check uses the production loader, compiled pins,
drawer example and common corrections. It needs no network access.
Routine CI uses synthetic data and leaves this refresh check to the
person qualifying the files.

## Delivery and acceptance

| Issue | Needs | Outcome |
| --- | --- | --- |
| [S1a · #1218](https://github.com/crowbaros/crowbaros/issues/1218) | None | Ship a verified US English dictionary with Base |
| [S1b · #1219](https://github.com/crowbaros/crowbaros/issues/1219) | S1a | Check words and rank suggestions in a shared Rust library |
| [S1c · #1220](https://github.com/crowbaros/crowbaros/issues/1220) | None | Find editable prose in mixed technical text |
| [S2a · #1221](https://github.com/crowbaros/crowbaros/issues/1221) | S1b | Save the spelling preference and personal words through named actions |
| [S2b · #1222](https://github.com/crowbaros/crowbaros/issues/1222) | S2a | Make one Input switch and personal dictionary work across apps |
| [S3a · #1223](https://github.com/crowbaros/crowbaros/issues/1223) | S1c, S2b | Offer corrections in Agent messages and custom answers |
| [S3b · #1224](https://github.com/crowbaros/crowbaros/issues/1224) | S3a | Check quote comments and editable thread titles |
| [S4 · #1225](https://github.com/crowbaros/crowbaros/issues/1225) | S3a | Check plain text and Markdown in Editor without slowing edits |
| [S5a · #1226](https://github.com/crowbaros/crowbaros/issues/1226) | S3b | Correct editable screenshot labels without changing the image |
| [S5b · #1227](https://github.com/crowbaros/crowbaros/issues/1227) | S4, S5a | Verify spelling across the desktop and its failure cases |

## Checking the desktop

From the repository root, with the [Interface build dependencies](../../apps/editor/README.md#build-and-run-on-void)
installed, run

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
python3 libs/crowbar-spelling/tests/fixtures/desktop.py
```

The [driver](../../libs/crowbar-spelling/tests/fixtures/desktop.py) builds
test binaries and runs them in separate processes with a temporary home,
synthetic text and a small dictionary with its own checksums. Once built,
the check runs offline without a display, guest or live harness. The apps
use GPUI test windows. The launcher serves its usual requests on private
sockets. The driver synchronizes the apps at each step so it can hold
pending checks and replace files without timing guesses.

1. Start with no preferences. Correct a word with the keyboard, undo and
   ignore it in the drawer. Block a personal write, check that the draft
   survives and retry. Use the learned name in Editor, then undo and redo
   the correction. Check that the saved settings are private.
2. Restart with the same profile. Remove the word in Editor and check
   the drawer updates. With large Unicode pastes pending in both apps,
   turn the Input switch off with Space, then back on with Enter. Check
   the text survives, old results expire and fresh marks appear.
3. Restart after removal. Start with the dictionary missing, supply a
   damaged copy, then repair it. Check sending in the drawer, exact bytes
   on disk in Editor and the message beside the switch. For both dictionary
   failures and a failed personal write, compare the copied PNG and the
   bytes sent for saving against pixels rendered from the finished label.
   After repair, check that marks and corrections return and the next
   screenshot still contains only the finished label.

The driver runs the ignored peer tests explicitly. The regular suites
cover thread and tab changes, stale lookups, input method composition,
light and dark palette contrast, technical and masked inputs, large
documents, incremental Markdown scans and ordinary editing shortcuts.
To run both sets of checks locally, follow the desktop command with

```sh
cargo test --locked --all-features -p crowbar-spelling -p crowbar-actions \
  -p crowbar-ui -p crowbar-launcher -p crowbaros-shell -p crowbaros-editor \
  -p crowbaros-studio-settings
```

For the installed English files, use the separate
[dictionary refresh check](#verifying-a-dictionary-refresh).

### Visual checks on request

Follow the [graphical guest rules](../../AGENTS.md#check-uiux-changes) with a fresh
build and synthetic text. In a light and a dark theme, inspect wave
contrast, baseline and wrapping in a narrow drawer and in Editor. Check
that menus stay on screen at the edges, keyboard focus stays visible and
a real input method keeps its composition underline until commit. Try a
wrapped screenshot label and compare the finished picture to the preview.
Capture only the synthetic work and record the revision and checks.
