// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;

#[test]
fn passages_stand_above_their_comments_and_the_message_comes_last() {
    let passages = [
        Passage {
            header: Some("From the page".into()),
            body: Some(blockquote("One\n\nTwo")),
            comment: " Why? ",
        },
        Passage {
            header: None,
            body: None,
            comment: " ",
        },
        Passage {
            header: None,
            body: Some(blockquote("Three")),
            comment: "",
        },
    ];
    assert_eq!(
        compose_message(passages, " Explain \n"),
        "From the page\n> One\n>\n> Two\n\nWhy?\n\n> Three\n\nExplain"
    );
}

proptest! {
    #[test]
    fn every_line_of_a_passage_stays_quoted_and_can_be_read_back(text in "[a-z>` #\n]{0,60}", draft in "[a-z]{1,8}") {
        let passage = Passage { header: None, body: Some(blockquote(&text)), comment: "" };
        let message = compose_message([passage], &draft);
        let quoted = message.strip_suffix(&format!("\n\n{draft}")).unwrap();
        let lines: Option<Vec<_>> = quoted
            .split('\n')
            .map(|line| if line == ">" { Some("") } else { line.strip_prefix("> ") })
            .collect();
        prop_assert_eq!(lines.unwrap().join("\n"), text);
    }
}
