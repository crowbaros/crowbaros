use super::*;
use crate::drawer::selection::{BlockKind, SelectableSegmentSpec, word_bounds};
use std::ops::Range;

const MAX_ROWS: usize = 256;
const SIGN_WIDTH: f32 = 18.;

fn location(header: &str) -> Option<String> {
    fn lines(range: &str) -> Option<String> {
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        let start = start.parse::<u64>().ok()?;
        match count.parse::<u64>().ok()? {
            0 => None,
            1 => Some(format!("Line {start}")),
            n => Some(format!("Lines {start}–{}", start.checked_add(n - 1)?)),
        }
    }
    let (before, after) = header.strip_prefix("@@ -")?.strip_suffix(" @@")?.split_once(" +")?;
    match (lines(before), lines(after)) {
        (Some(a), Some(b)) if a != b => Some(format!("{a} → {b}")),
        (a, b) => a.or(b),
    }
}

fn changed_words(line: &str, other: &str) -> Option<Range<usize>> {
    let start = line
        .chars()
        .zip(other.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = line[start..]
        .chars()
        .rev()
        .zip(other[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let end = line.len() - suffix;
    if start == end {
        return None;
    }
    let span = word_bounds(line, start).start..word_bounds(line, end - 1).end;
    (span.len() < line.len()).then_some(span)
}

fn replacement(lines: &[&str], index: usize) -> Option<Range<usize>> {
    let removed = if lines[index].starts_with('-') {
        index
    } else {
        index.checked_sub(1)?
    };
    if removed > 0 && lines[removed - 1].starts_with('-')
        || lines.get(removed + 2).is_some_and(|line| line.starts_with('+'))
    {
        return None;
    }
    let old = lines[removed].strip_prefix('-')?;
    let new = lines.get(removed + 1)?.strip_prefix('+')?;
    if removed == index {
        changed_words(old, new)
    } else {
        changed_words(new, old)
    }
}

fn segment(
    sel: &SelectionRenderCtx<'_>,
    scope: &str,
    text: &str,
    join: &'static str,
    accents: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
) -> AnyElement {
    sel.selectable(SelectableSegmentSpec {
        block_kind: BlockKind::CodeLine {
            block_id: scope.to_owned(),
            language: Some("diff".into()),
        },
        scope: scope.to_owned(),
        text: StyledText::new(text.to_owned()).with_highlights(accents),
        display_text: text.to_owned(),
        spans: Vec::new(),
        labels: Vec::new(),
        join_plain: join.into(),
        join_markdown: join.into(),
        links: Vec::new(),
    })
}

fn compact(scope: &str, text: &str, sel: &SelectionRenderCtx<'_>, p: Palette) -> Div {
    let ink = |tone| HighlightStyle::color(rgb(crowbar_theme::ensure_contrast(tone, style::block_fill(p), 4.5)).into());
    let (added, removed, location) = (ink(p.success()), ink(p.danger()), ink(p.muted));
    let mut start = 0;
    let accents = text.split_inclusive('\n').filter_map(|line| {
        let range = start..start + line.len();
        start = range.end;
        let tone = match line.as_bytes().first()? {
            b'+' => added,
            b'-' => removed,
            b'@' => location,
            _ => return None,
        };
        Some((range, tone))
    });
    div().p(px(6.)).child(segment(sel, scope, text, "", accents))
}

pub(super) fn render(scope: &str, text: &str, sel: &SelectionRenderCtx<'_>, p: Palette) -> Div {
    let mut body = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .px(px(6.))
        .pb(px(6.))
        .text_size(p.mono.px(style::UI))
        .line_height(p.mono.line(19.))
        .text_color(rgb(p.text))
        .font(literal_font(p.mono));
    let lines = text.lines().take(MAX_ROWS + 1).collect::<Vec<_>>();
    if lines.len() > MAX_ROWS {
        return body.child(compact(scope, text.strip_suffix('\n').unwrap_or(text), sel, p));
    }
    for (index, &line) in lines.iter().enumerate() {
        let tone = match line.as_bytes().first() {
            Some(b'-') => Some(p.danger()),
            Some(b'+') => Some(p.success()),
            Some(b' ') => None,
            _ => {
                let label = location(line);
                body = body.child(
                    div()
                        .pl(px(6.) + p.grow(SIGN_WIDTH))
                        .pr(px(6.))
                        .py(px(7.))
                        .font(literal_font(p.interface))
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(19.))
                        .text_color(rgb(p.muted))
                        .child(segment(sel, scope, label.as_deref().unwrap_or(line), "\n", [])),
                );
                continue;
            }
        };
        let (sign, content) = line.split_at(1);
        let block = style::block_fill(p);
        let background = tone.map_or(block, |color| style::mix(block, color, 0.10));
        let ink = crowbar_theme::ensure_contrast(tone.unwrap_or(p.muted), background, 7.);
        let highlight = tone.and_then(|color| {
            let range = replacement(&lines, index)?;
            let fill = style::mix(block, color, 0.38);
            Some((
                range,
                HighlightStyle {
                    color: Some(rgb(crowbar_theme::ensure_contrast(p.text, fill, 4.5)).into()),
                    background_color: Some(rgb(fill).into()),
                    ..Default::default()
                },
            ))
        });
        body = body.child(
            div()
                .flex()
                .items_start()
                .w_full()
                .min_w_0()
                .px(px(6.))
                .py(px(4.))
                .min_h(p.grow(26.))
                .bg(rgb(background))
                .text_color(rgb(crowbar_theme::ensure_contrast(p.text, background, 4.5)))
                .child(
                    div()
                        .flex_none()
                        .w(p.grow(SIGN_WIDTH))
                        .text_color(rgb(ink))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(segment(sel, scope, sign, "\n", [])),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(segment(sel, scope, content, "", highlight)),
                ),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{changed_words, location, replacement};

    #[test]
    fn the_line_label_preserves_both_ranges_when_they_differ() {
        assert_eq!(location("@@ -1 +1 @@").as_deref(), Some("Line 1"));
        assert_eq!(location("@@ -4,3 +5 @@").as_deref(), Some("Lines 4–6 → Line 5"));
        assert_eq!(location("@@ -0,0 +1,2 @@").as_deref(), Some("Lines 1–2"));
        assert_eq!(location("@@ -3 +2,0 @@").as_deref(), Some("Line 3"));
        assert!(location("… Diff truncated").is_none());
    }

    #[test]
    fn emphasize_only_the_changed_words_in_an_unambiguous_pair() {
        let lines = [
            " context",
            "-The ferry leaves at dawn.",
            "+The ferry leaves at noon.",
            " context",
        ];
        assert_eq!(&lines[1][1..][replacement(&lines, 1).unwrap()], "dawn");
        assert_eq!(&lines[2][1..][replacement(&lines, 2).unwrap()], "noon");
        let lines = ["-Un café froid.", "+Un café chaud."];
        assert_eq!(&lines[1][1..][replacement(&lines, 1).unwrap()], "chaud");
        for lines in [["-one", "-two", "+three"], ["-one", "+two", "+three"]] {
            for i in 0..3 {
                assert!(replacement(&lines, i).is_none());
            }
        }
        assert_eq!(changed_words("海", "海岸"), None);
        assert_eq!(changed_words("🚢 ferry", "⛴ ferry"), Some(0..4));
    }
}
