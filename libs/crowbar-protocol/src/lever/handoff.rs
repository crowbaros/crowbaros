use super::{FleetAssignment, GoalWork, visible_in_text};

fn quoted(value: &str) -> String {
    let mut text = String::with_capacity(value.len() + 2);
    text.push('"');
    let mut before = None;
    let mut rest = value.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '"' | '\\' => text.extend(['\\', c]),
            _ if visible_in_text(before, c, rest.peek().copied()) => text.push(c),
            _ => text.extend(c.escape_unicode()),
        }
        before = Some(c);
    }
    text.push('"');
    text
}

impl FleetAssignment {
    pub fn handoff_detail(&self, parent: &str, group: Option<&str>, goal: Option<&GoalWork>) -> String {
        use std::fmt::Write;
        let peer = &self.pair.peer;
        let work = &self.work;
        let mut text = format!(
            "To {} · {}\nThread {}\n{} · {} · {}\n{}\n{}\n\nA new child there will return its answer to {} on {}. Only {} can confirm Stop.",
            peer.name,
            peer.id.0,
            quoted(&self.thread),
            quoted(&work.instance),
            quoted(&work.model),
            quoted(&work.effort),
            work.access.label(),
            work.access.description(),
            quoted(parent),
            self.pair.local.name,
            peer.name,
        );
        for (label, value) in [
            ("Purpose", work.purpose.as_deref()),
            ("Brief", Some(work.brief.as_str())),
            ("Done when", work.done_when.as_deref()),
            ("Stop when", work.stop_when.as_deref()),
            ("Group on this machine", group),
        ] {
            if let Some(value) = value {
                let _ = write!(text, "\n\n{label}");
                for line in value.split('\n') {
                    let _ = write!(text, "\n{}", quoted(line));
                }
            }
        }
        if let Some(goal) = goal {
            let _ = write!(
                text,
                "\n\nGoal on this machine\n{} · Revision {}",
                quoted(&goal.goal),
                goal.expected_revision
            );
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_quotes_preserve_visible_text_and_escape_literal_delimiters_and_hidden_text() {
        for value in ["ที่", "हिन्दी", "क्\u{200d}ष", "⚠️", "👩\u{200d}💻", "cafe\u{301}"]
        {
            assert_eq!(quoted(value), format!("\"{value}\""));
        }
        assert_eq!(quoted("a\"b\\c"), "\"a\\\"b\\\\c\"");
        for c in [
            '\u{200d}', '\u{fe0f}', '\u{2066}', '\u{202e}', '\u{a0}', '\u{ad}', '\0', '\n',
        ] {
            assert_eq!(quoted(&c.to_string()), format!("\"{}\"", c.escape_unicode()));
        }
    }
}
