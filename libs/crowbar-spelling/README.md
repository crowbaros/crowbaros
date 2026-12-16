# crowbar-spelling

This headless library locates prose, checks it offline and suggests
corrections. It has no UI, harness or settings dependency. A control
decides whether to opt in before passing any text. Never pass a password,
masked field, read-only content, hint, attachment or quoted material.

## Checking a word

On a background worker call `Checker::load()`. Concurrent callers share
one successful load per process. On `Err(Unavailable)` keep editing with
no marks, and retry on the next refresh. Only Base's verified English
pair and reviewed vocabulary are accepted. The embedded checksums come
from [the same pins](../../base/desktop/spelling/SHA256SUMS) as the
image build.

Call `with_personal` with the person's complete list of preferred
spellings on each change. The result is a new snapshot. Drop results
from workers using an older snapshot. The first spelling of a duplicate
wins. Shipped words cannot become personal entries. `word_key` compares
Unicode lowercase forms and treats straight and curly apostrophes alike.
It accepts one word of up to 128 UTF-8 bytes, with combining marks after
letters and apostrophes between letters.

Call `check` on each eligible slice. Mark only `Check::Misspelled`.
`Check::Learned` identifies a removable word. A known shipped word or
an ineligible input needs no action. Only call `suggestions` on a menu
request. It can return zero to five choices. Edits include adjacent
swaps, insertions, deletions and substitutions, with one edit for short
words and up to two from five characters onwards. Swaps and repeated
letters win ties before vocabulary source and shared prefix. Distance
counts Unicode scalar values. A word marked `NOSUGGEST` stays hidden
even if another entry shares its comparison key.

Ordinary English corrections follow the typed initial capital, all
capitals and curly apostrophe. This includes names that double as
ordinary words such as `lever`. Distinctive names such as `CrowbarOS`
and learned words retain their preferred spelling. Keep the person's
original text until they choose a replacement.

See [the engine choice](../../docs/development/spelling-plan.md#the-english-engine)
for the supported rules, limitations and measurements.

## Finding words

For a short field, call `Prose::Plain.words(text, &[])`. Choose
`Prose::Drawer` for messages with slash commands, `$skills` and quoted
`@"file paths"`. Supply any other structured spans, including settings
arguments such as `xhigh` in `/effort xhigh`, in the second argument as
half-open UTF-8 byte ranges. A protected span cannot open a
code fence. Use `Prose::Markdown` for a Markdown document.

Each result is a range in the original string. For example,
`$review the instalation notes in README.md` yields `the`, `instalation`,
`notes` and `in`. Pass those slices to the dictionary. A correction
replaces just one range at the same revision. Apostrophes inside a word
and combining marks belong to it. Quotes around it and emoji beside it
stay in place.

This is a conservative scanner for writing fields. It skips ambiguous
technical tokens such as dotted names, paths, flags, hyphenated names
and mixed-case identifiers. All-capital words go to the dictionary.
Backticks and fenced code are recognized in every mode.
Drawer and Markdown recognize link labels, destinations, reference
definitions, HTML markup and comments. Markdown also skips indented
code. An unfinished inline code span, element or destination can hide
text up to the next blank line. An open fence continues until a matching
closer or the end of its list or quote.

## Updating a document

Keep one `Lines` value per document and format. The caller owns the
document and any marks, stored relative to their lines. `Lines` records
only changes of context, so a run of ordinary prose needs at most one
entry. Each block of at most 512 transitions uses relative row positions.
An edit that adds or removes lines shifts whole blocks after the edit.
The line API takes eligible text. Structured exclusions belong to
the short-field API above.

1. Start with `Lines::default()`. Use `replace(0..0, line_count, scan)`
   for a complete scan. The callback receives a row and its incoming
   `Context`. Read just that row and return
   `format.scan_line(context, line, |range| …)`. Word ranges are relative
   to the line, with or without a trailing LF or CRLF.
2. For an edit, give `replace` the old range of **whole** affected lines
   and the count of replacement lines. Include both sides of a join or
   split. An edit within row five is `5..6` with one replacement line.
   Shift stored rows with the edit and replace all marks on each visited
   row, including rows with no words.
3. The callback visits the replacement and continues into the unchanged
   suffix only until its incoming context matches. `replace` returns the
   visited range or `None` for an invalid edit. Reset on a missed edit or
   format change. `before(row)` provides the context for a later scan of
   a known row. Never apply results to a different document revision.

For bounded work, call `invalidate(old, inserted)` for each edit and
`scan_pending` on a worker. Return `None` before reading the next line
when a batch reaches its budget. New edits can interrupt a batch.
`pending()` gives the first row still to scan. Only contexts through
that boundary are ready to use. Resume until no work remains.

Run `cargo test --locked -p crowbar-spelling` for synthetic range and
incremental checks.
