# crowbar-spelling

This headless library locates editable prose. It has no UI, harness or
settings dependency. A control decides whether to opt in before passing
any text. Never pass a password, masked field, read-only content, hint,
attachment or quoted material.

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
entry. The line API takes eligible text. Structured exclusions belong to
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

Run `cargo test --locked -p crowbar-spelling` for synthetic range and
incremental checks.
