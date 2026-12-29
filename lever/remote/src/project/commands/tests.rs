// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;

fn info(kind: Kind, name: &str) -> CommandInfo {
    CommandInfo {
        kind,
        name: name.into(),
        ..Default::default()
    }
}

fn kind() -> impl Strategy<Value = Kind> {
    prop::sample::select(vec![
        Kind::Slash,
        Kind::Skill,
        Kind::Compact,
        Kind::Planning,
        Kind::Speed,
        Kind::Context,
        Kind::Limits,
    ])
}

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z]{1,8}",
        "[a-z]{120,136}",
        ".{0,6}",
        prop::sample::select(DrawerCommand::ALL.to_vec()).prop_map(|own| own.name().to_uppercase()),
    ]
}

proptest! {
    #[test]
    fn a_client_gets_exactly_the_commands_it_can_send_in_order_and_within_bounds(
        list in prop::collection::vec((kind(), name(), ".{0,300}", prop::option::of("[ a-z\n]{0,300}")), 0..40)
    ) {
        let list: Vec<_> = list.into_iter().map(|(kind, name, description, hint)| CommandInfo { kind, name, description, hint }).collect();
        let (sent, more) = commands(&list);
        prop_assert!(!more);
        let expected: Vec<_> = list.iter().filter(|c| {
            !c.name.is_empty() && c.name.len() <= 128 && (c.kind == Kind::Skill
                || (local::has_command_candidate(&format!("/{}", c.name)) && !c.name.contains(char::is_whitespace)))
        }).map(|c| c.name.as_str()).collect();
        prop_assert_eq!(sent.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), expected);
        for text in sent.iter().flat_map(|c| [Some(&c.description), c.hint.as_ref()]).flatten() {
            prop_assert!(text.chars().count() <= 240 && !text.contains('\n'));
        }
        prop_assert!(sent.iter().all(|c| c.hint.as_deref() != Some("")));
    }
}

#[test]
fn a_list_past_the_limit_says_there_is_more_only_when_a_sendable_command_was_cut() {
    let mut list: Vec<_> = (0..1024).map(|n| info(Kind::Slash, &format!("c{n}"))).collect();
    list.push(info(Kind::Slash, "stop"));
    let (sent, more) = commands(&list);
    assert_eq!((sent.len(), more), (1024, false));
    list.push(info(Kind::Skill, "stop"));
    let (sent, more) = commands(&list);
    assert_eq!((sent.len(), more), (1024, true));
}
