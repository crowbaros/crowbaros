// SPDX-License-Identifier: MIT
use super::{ActionId, CatalogDescription, catalog_of};
use crate::ActionError;
use std::collections::BTreeSet;

impl ActionId {
    /// The words a person types after `crowbar` to run this action.
    pub fn words(self) -> Vec<&'static str> {
        match self.act().strip_prefix("placement-") {
            Some(act) if self.thing() == "windows" => vec!["windows", "placement", act],
            _ => vec![self.thing(), self.act()],
        }
    }

    fn is_named_by(self, names: &[String]) -> bool {
        self.words()
            .starts_with(&names.iter().map(String::as_str).collect::<Vec<_>>())
            || names == [self.thing(), self.act()]
    }
}

/// The catalog of [`describe`](super::describe) with only the actions that
/// `names` names: a thing, or a thing and an act. Every entry is as the full
/// catalog has it.
pub fn describe_only(names: &[String]) -> Result<CatalogDescription, ActionError> {
    let named: Vec<ActionId> = ActionId::ALL
        .iter()
        .copied()
        .filter(|id| id.is_named_by(names))
        .collect();
    if names.is_empty() || named.is_empty() {
        return Err(unknown(names));
    }
    Ok(catalog_of(&named))
}

fn unknown(names: &[String]) -> ActionError {
    let thing = names.first().map_or("", String::as_str);
    let acts: Vec<String> = ActionId::ALL
        .iter()
        .copied()
        .filter(|id| id.thing() == thing)
        .map(|id| id.words()[1..].join(" "))
        .collect();
    ActionError::invalid_input(if acts.is_empty() {
        let things: BTreeSet<&str> = ActionId::ALL.iter().copied().map(ActionId::thing).collect();
        format!(
            "Unknown thing '{}'. Choose one of: {}. Run 'crowbar --help' to list every action.",
            thing.escape_debug(),
            things.into_iter().collect::<Vec<_>>().join(", ")
        )
    } else {
        format!(
            "Unknown action '{}'. The acts of '{thing}' are: {}.",
            names.join(" ").escape_debug(),
            acts.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::describe;
    use super::*;

    fn named(names: &[&str]) -> Result<CatalogDescription, ActionError> {
        describe_only(&names.iter().map(ToString::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn every_action_is_described_alone_as_the_full_catalog_has_it() {
        let full = describe();
        for (id, entry) in ActionId::ALL.iter().copied().zip(&full.actions) {
            for names in [vec![id.thing(), id.act()], id.words()] {
                let one = named(&names).unwrap();
                assert_eq!(one.actions, std::slice::from_ref(entry), "{names:?}");
                assert_eq!(one.schema_version, full.schema_version);
                let name = format!("{} {}", id.thing(), id.act());
                assert_eq!(one.person_only.contains(&name), full.person_only.contains(&name));
                assert!(one.person_only.len() <= 1, "{names:?}");
                assert_eq!(one.prepared.contains(&name), full.prepared.contains(&name));
            }
        }
    }

    #[test]
    fn a_thing_is_described_by_all_of_its_entries_in_order_and_no_others() {
        let full = describe();
        let things: BTreeSet<&str> = ActionId::ALL.iter().copied().map(ActionId::thing).collect();
        for thing in things {
            let expected: Vec<_> = full.actions.iter().filter(|a| a.thing == thing).cloned().collect();
            assert_eq!(named(&[thing]).unwrap().actions, expected, "{thing}");
        }
        let placement = named(&["windows", "placement"]).unwrap().actions;
        assert_eq!(placement.len(), 4);
        assert!(placement.iter().all(|a| a.act.starts_with("placement-")));
    }

    #[test]
    fn an_unknown_name_is_refused_with_the_choices_there_are() {
        let acts = named(&["theme", "paint"]).unwrap_err().message;
        for id in ActionId::ALL.iter().copied().filter(|id| id.thing() == "theme") {
            assert!(acts.contains(id.act()), "{acts}");
        }
        assert!(!acts.contains("displays"), "{acts}");
        let things = named(&["them"]).unwrap_err().message;
        for id in ActionId::ALL {
            assert!(things.contains(id.thing()), "{things}");
        }
        assert!(things.contains("crowbar --help"), "{things}");
        for names in [
            vec![],
            vec![""],
            vec!["theme", ""],
            vec!["theme", "edit", "more"],
            vec!["Theme"],
        ] {
            assert_eq!(
                named(&names).unwrap_err().kind,
                crate::ErrorKind::InvalidInput,
                "{names:?}"
            );
        }
    }
}
