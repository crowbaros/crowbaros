// SPDX-License-Identifier: MIT

/// One quoted passage of a message, with its parts already in Markdown.
pub struct Passage<'a> {
    /// Where the passage comes from, on a line above it.
    pub header: Option<String>,
    pub body: Option<String>,
    pub comment: &'a str,
}

/// `text` as a Markdown blockquote.
pub fn blockquote(text: &str) -> String {
    let lines = text.split('\n').map(|line| {
        if line.is_empty() {
            ">".to_owned()
        } else {
            format!("> {line}")
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The Markdown Lever records for a message: each passage with its comment
/// below it, then what the person wrote.
pub fn compose_message<'a>(passages: impl IntoIterator<Item = Passage<'a>>, draft: &str) -> String {
    let mut sections = Vec::new();
    for Passage { header, body, comment } in passages {
        let quoted: Vec<_> = header.into_iter().chain(body).collect();
        if !quoted.is_empty() {
            sections.push(quoted.join("\n"));
        }
        sections.push(comment.trim().to_owned());
    }
    sections.push(draft.trim().to_owned());
    sections.retain(|section| !section.is_empty());
    sections.join("\n\n")
}

#[cfg(test)]
mod tests;
