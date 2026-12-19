use crowbar_protocol::lever::{LinkTarget, message_fragment};

#[derive(Default)]
pub(crate) struct AnswerLinks {
    pending: String,
    destination: Option<usize>,
    label_closed: bool,
    code: Code,
    escaped: bool,
    image: bool,
}

#[derive(Default)]
struct Code {
    fence: Option<(char, usize)>,
    inline: usize,
    run: Option<(char, usize, bool)>,
    indent: usize,
    body: bool,
    list: bool,
    marker: bool,
    closing: bool,
}

impl Code {
    fn literal(&mut self, c: char, escaped: bool) -> bool {
        if let Some((mark, width, leading)) = self.run.take() {
            if c == mark {
                self.run = Some((mark, width + 1, leading));
                return true;
            }
            if let Some((fence, count)) = self.fence {
                self.closing = leading && mark == fence && width >= count;
            } else if self.inline != 0 {
                if mark == '`' && width == self.inline {
                    self.inline = 0;
                }
            } else if leading && width >= 3 {
                self.fence = Some((mark, width));
            } else if mark == '`' {
                self.inline = width;
            }
        }
        if c == '\n' {
            if self.closing {
                self.fence = None;
                self.closing = false;
            }
            if !self.body {
                self.inline = 0;
                self.list = false;
            }
            self.marker = false;
            self.body = false;
            self.indent = 0;
        } else if matches!(c, ' ' | '\t') {
            if !self.body {
                self.indent += if c == '\t' { 4 } else { 1 };
            } else if self.marker {
                self.list = true;
                self.indent = 0;
                self.marker = false;
            }
        } else {
            if !self.body {
                self.marker = self.fence.is_none()
                    && self.inline == 0
                    && (self.indent < 4 || self.list)
                    && matches!(c, '-' | '+' | '*');
                self.list = false;
            } else {
                self.marker = false;
            }
            self.closing = false;
            if matches!(c, '`' | '~') && (!escaped || self.inline != 0 || self.fence.is_some()) {
                self.run = Some((c, 1, !self.body && self.indent < 4));
            }
            self.body = true;
        }
        self.inline != 0 || self.fence.is_some() || self.indent >= 4
    }
}

impl AnswerLinks {
    pub(crate) fn push(&mut self, piece: &str) -> String {
        let mut out = String::with_capacity(piece.len());
        for c in piece.chars() {
            let literal = self.code.literal(c, self.escaped);
            let escaped = self.escaped;
            let starts = c == '[' && !escaped && !self.image && !literal;
            let closed = std::mem::replace(&mut self.label_closed, c == ']' && !escaped && !literal);
            self.image = c == '!' && !self.escaped;
            self.escaped = c == '\\' && !self.escaped;
            if !self.pending.is_empty()
                && (c == '\n'
                    || (c == '[' && (!escaped || literal))
                    || (literal && c == ']')
                    || self.pending.len() >= 4096
                    || (closed && c != '('))
            {
                out.push_str(&self.pending);
                self.pending.clear();
                self.destination = None;
            }
            if starts || !self.pending.is_empty() {
                if c == '(' && !literal && self.destination.is_none() && closed {
                    self.destination = Some(self.pending.len() + 1);
                }
                if c == ')'
                    && !literal
                    && let Some(at) = self.destination.take()
                {
                    let title = &self.pending[1..at - 2];
                    let parsed = LinkTarget::parse(&self.pending[at..]);
                    if let Some(id) = parsed.thread_id()
                        && !title.trim().is_empty()
                    {
                        let mut chars = title.trim().chars().peekable();
                        while let Some(ch) = chars.next() {
                            if ch == '\\'
                                && let Some(escaped) = chars.next_if(char::is_ascii_punctuation)
                            {
                                out.push(escaped);
                            } else {
                                out.push(ch);
                            }
                        }
                        out.push_str(" (");
                        out.push_str(id);
                        if let Some(fragment) = parsed.point().and_then(message_fragment) {
                            out.push('#');
                            out.push_str(&fragment);
                        }
                        out.push(')');
                    } else {
                        out.push_str(&self.pending);
                        out.push(c);
                    }
                    self.pending.clear();
                } else {
                    self.pending.push(c);
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    pub(crate) fn interrupt(&mut self) -> String {
        self.code.literal('\n', false);
        self.code.inline = 0;
        self.destination = None;
        self.escaped = false;
        self.label_closed = false;
        self.image = false;
        std::mem::take(&mut self.pending)
    }

    pub(crate) fn finish(&mut self) -> String {
        std::mem::take(self).pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(answer: &str) -> String {
        let mut links = AnswerLinks::default();
        let mut shown = links.push(answer);
        shown.push_str(&links.finish());
        shown
    }

    #[test]
    fn thread_links_render_once_across_any_chunk_boundary() {
        let raw = "First [Résumé](crowbar-thread://t-abc) then [Two](crowbar-thread://t-2)!";
        let expected = "First Résumé (t-abc) then Two (t-2)!";
        for (split, _) in raw.char_indices() {
            let mut links = AnswerLinks::default();
            let mut out = links.push(&raw[..split]);
            out.push_str(&links.push(&raw[split..]));
            out.push_str(&links.finish());
            assert_eq!(out, expected, "{split}");
        }
    }

    #[test]
    fn code_escapes_ordinary_links_and_hostile_destinations_remain_literal() {
        let link = "[Result](crowbar-thread://t-abc)";
        let examples = format!(
            "\\{link} !{link} `{link}` ``a`b {link}``\n    {link}\n~~~md\n{link}\n~~~\n````\n```\n{link}\n````\n"
        );
        let raw = format!("{examples}**more** [Doc](https://example.org)\n[Bad](crowbar-thread://t-abc@other)\n{link}");
        let mut links = AnswerLinks::default();
        let mut out = String::new();
        for c in raw.chars() {
            out.push_str(&links.push(&c.to_string()));
        }
        out.push_str(&links.finish());
        assert_eq!(out, format!("{}Result (t-abc)", raw.strip_suffix(link).unwrap()));
    }

    #[test]
    fn nested_code_and_a_broken_code_span_do_not_capture_later_links() {
        let link = "[Example](crowbar-thread://t-abc)";
        let nested = format!("[see `{link}`]");
        let raw = format!("{nested}\n\nUse ` carefully.\n\n{link}");
        let expected = format!("{nested}\n\nUse ` carefully.\n\nExample (t-abc)");
        assert_eq!(display(&raw), expected);
        for (split, _) in raw.char_indices() {
            let mut links = AnswerLinks::default();
            let mut output = links.push(&raw[..split]);
            output.push_str(&links.push(&raw[split..]));
            output.push_str(&links.finish());
            assert_eq!(output, expected, "{split}");
        }
    }

    #[test]
    fn an_indented_list_continuation_preserves_links_and_an_indented_code_block_does_not() {
        let link = "[Check](crowbar-thread://t-abc)";
        let raw = format!("- Parent\n    - {link}\n        * {link}\n\n    - {link}\n");
        assert_eq!(
            display(&raw),
            format!("- Parent\n    - Check (t-abc)\n        * Check (t-abc)\n\n    - {link}\n")
        );
    }

    #[test]
    fn escaped_brackets_in_a_label_survive_every_chunk_boundary() {
        let source = r"[Fix \[CI\] and \](notes)](crowbar-thread://t-abc)";
        for (split, _) in source.char_indices() {
            let mut links = AnswerLinks::default();
            let mut output = links.push(&source[..split]);
            output.push_str(&links.push(&source[split..]));
            output.push_str(&links.finish());
            assert_eq!(output, "Fix [CI] and ](notes) (t-abc)", "{split}");
        }
    }

    #[test]
    fn escaped_closing_brackets_stay_literal_on_every_chunk_boundary() {
        let source = r"[Title\](crowbar-thread://t-abc)";
        for (split, _) in source.char_indices() {
            let mut links = AnswerLinks::default();
            let mut output = links.push(&source[..split]);
            output.push_str(&links.push(&source[split..]));
            output.push_str(&links.finish());
            assert_eq!(output, source, "{split}");
        }
    }

    #[test]
    fn a_second_destination_cannot_replace_the_first_and_a_code_label_is_supported() {
        let malformed = "[a](b](crowbar-thread://t-1)";
        assert_eq!(display(malformed), malformed);
        assert_eq!(display("[`Title`](crowbar-thread://t-1)"), "`Title` (t-1)");
        let example = "See [example: `[Title](crowbar-thread://t-1)`";
        assert_eq!(display(example), example);
    }

    #[test]
    fn prose_streams_immediately_and_an_incomplete_link_flushes_at_the_end() {
        let mut links = AnswerLinks::default();
        assert_eq!(links.push("Here is [the"), "Here is ");
        assert_eq!(links.push(" turn](crowbar-thread://"), "");
        assert_eq!(links.finish(), "[the turn](crowbar-thread://");
        let long = format!("[{}", "x".repeat(10_000));
        assert_eq!(links.push(&long), long);
        assert_eq!(links.push("[Next](crowbar-thread://t-3)"), "Next (t-3)");
    }

    #[test]
    fn message_links_keep_their_fragment_across_chunk_boundaries() {
        let source =
            "See [Message](crowbar-thread://t-abc#turn-3) and [Follow-up](crowbar-thread://t-abc#turn-3-steer-1).";
        for (split, _) in source.char_indices() {
            let mut links = AnswerLinks::default();
            let mut output = links.push(&source[..split]);
            output.push_str(&links.push(&source[split..]));
            output.push_str(&links.finish());
            assert_eq!(
                output, "See Message (t-abc#turn-3) and Follow-up (t-abc#turn-3-steer-1).",
                "{split}"
            );
        }
    }
}
