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

[Editor](../../apps/editor/src/document.rs) falls back to plain text for
unrecognized extensions. Decide spelling eligibility separately and
recheck it after Save as. In Markdown, check prose and link labels while
skipping markup, link destinations, inline code and code blocks.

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
notices](../../base/README.md#offline-spelling). Keep the Hunspell data
independent of the engine. See [dictionary qualification](#dictionary-qualification)
for the measurements and licensing constraints.

**Shared checks.** A headless Rust library finds eligible words, checks
them and ranks guesses. Load dictionary data on demand once per process.
Share field behavior through [crowbar-ui](../../libs/crowbar-ui/README.md).
The [composer](../../apps/shell/src/composer.rs) uses the shared text buffer,
single-line fields use TextInput and Editor uses gpui-component's EditorState.
Reuse its spelling and menu hooks where they fit. Check in the app that
owns the text. This needs no service, Fulcrum input access or call to Lever.

**Responsive editing.** Prioritize visible text, then check the rest in
bounded background work. After an edit, revisit affected ranges, extending
them until surrounding context agrees again, for example after a Markdown
fence changes. GPUI Component 0.12's spelling path converts the whole buffer
to a string on a changed revision. Keep that work out of each keystroke in
Editor, which opens files up to 32 MiB. Request guesses only on opening the
menu. Discard results for an old field, revision or dictionary. Revalidate
the targeted range before replacing anything.

**Persistent choices.** Follow the [action layer](../architecture.md#the-action-layer)
for the switch and explicit additions and removals. The UI, the
`crowbar` command and the Agent on request use the same actions. Keep
drafts, Ignore and routine checks local. Use private, bounded storage and
atomic updates under the person's account. The shell reaches that state
through the [launcher service](../architecture.md#who-a-program-is).
Use existing change notifications where possible and refresh after
reconnection. Keep personal words and drafts out of logs.

If the dictionary fails to load, skip checking and explain why beside the
switch. Preserve the saved preference. A failed personal update must leave
the last saved words intact. Keep the field usable throughout.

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

Start S1a and S1c independently. The drawer is the first place to try
corrections. After S3a, Editor and the remaining shell fields can proceed
independently. GitHub tracks blockers and each issue carries its own checks.

Use synthetic data for deterministic tests. Follow the
[repository checks](../../AGENTS.md#checks) for affected crates and Base
scripts. Graphical guest checks and captures remain on request.

- Compare incremental checks with a fresh scan across edits, Unicode,
  input method composition and multiline Markdown. Verify that typing a
  letter in a large document does bounded work when the context is unchanged.
- Correct the second of two identical words with the keyboard, undo once
  and verify the first never changed. Check ordinary selection and menu
  commands with a pointer. Checking alone must leave saved bytes and the
  document's modified state untouched.
- Ignore a word in one draft, switch threads and return. Teach a different
  word in the drawer, use it in Editor and remove it there. Verify live
  updates in both directions and persistence after restart.
- Disable checking during a large paste. Deliver an old result after a tab
  change. Neither may bring a stale mark back. Repeat with missing or
  corrupt data and verify that sending, saving and copying a screenshot
  still work. Check that exported pixels contain no spelling marks.
