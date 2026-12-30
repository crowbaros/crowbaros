use super::*;
use crate::lever::{ClientRequest, FleetMachine, FleetRequest, MachineId, ProjectPlace};
use proptest::prelude::*;
use serde_json::json;

#[test]
fn both_clients_can_show_printable_text_verbatim_without_activating_hidden_controls() {
    let text = "Don't use \"force\".\tUse a\\b.\nCafe\u{301} ☕\n";
    assert_eq!(definition_preview(text), text);
    for hidden in ['\r', '\0', '\x1b', '\u{202e}', '\u{2066}', '\u{200b}', '\u{feff}'] {
        let preview = definition_preview(&format!("a{hidden}b"));
        assert!(!preview.contains(hidden));
        assert!(preview.starts_with("a⟦") && preview.ends_with("⟧b"));
    }
}

#[test]
fn a_literal_escape_cannot_be_mistaken_for_a_hidden_character_in_a_comparison() {
    let left = "a\r\nb\\r\n";
    let right = "a\\r\nb\r\n";
    assert_eq!(left.len(), right.len());
    assert_ne!(definition_preview(left), definition_preview(right));
    assert_eq!(definition_preview(left), "a⟦CR⟧\nb\\r\n");
    assert_eq!(definition_preview("⟦CR⟧\r⟦"), "⟦⟦CR⟧⟦CR⟧⟦⟦");
    for hidden in ['\r', '\0', '\x1b', '\u{202e}', '\u{2066}', '\u{200b}', '\u{feff}'] {
        let shown = definition_preview(&hidden.to_string());
        assert_ne!(definition_preview(&shown), shown);
    }
}

fn path(raw: &str) -> DefinitionPath {
    DefinitionPath::try_from(raw.to_owned()).unwrap()
}

fn review(raw: &str) -> ReviewHome {
    let machine = |id: &str| FleetMachine {
        name: "Desk".into(),
        id: MachineId(id.repeat(43)),
    };
    let owner = FleetPair {
        local: machine("A"),
        peer: machine("B"),
        pairing: "P".repeat(43),
    };
    let definition = SharedDefinition {
        path: path(raw),
        removed_at: None,
    };
    ReviewHome {
        destination: FleetDestination {
            pair: owner.reversed(),
            address: "127.0.0.1:1234".parse().unwrap(),
        },
        file: HomeFile {
            offer: HomeOffer {
                owner,
                route: "Q".repeat(43),
                selection: HomeSelection {
                    revision: "a".repeat(40),
                    definitions: vec![definition],
                },
            },
            path: path(raw),
        },
        link: None,
    }
}

fn link(request: &ReviewHome) -> LinkedProject {
    LinkedProject {
        local: "here".into(),
        destination: FleetDestination {
            address: "127.0.0.1:4321".parse().unwrap(),
            ..request.destination.clone()
        },
        place: ProjectPlace {
            owner: request.destination.pair.peer.id.clone(),
            project: "there".into(),
            folder: "/example".into(),
            identity: "checked".into(),
        },
        name: "Draft".into(),
    }
}

#[test]
fn a_project_needs_its_own_link_and_other_scopes_keep_the_exact_path() {
    for scope in ["global", "machine/there", "harness/there", "project/there"] {
        let raw = format!("{scope}/instructions/style.md");
        let mut request = review(&raw);
        let project = scope.starts_with("project/");
        assert_eq!(request.target(), (!project).then(|| path(&raw)));
        request.link = Some(link(&request));
        assert_eq!(
            request.target(),
            project.then(|| path("project/here/instructions/style.md"))
        );
        for change in [
            |link: &mut LinkedProject| link.place.project = "other".into(),
            |link: &mut LinkedProject| link.place.owner = link.destination.pair.local.id.clone(),
            |link: &mut LinkedProject| link.destination.pair.pairing = "new".into(),
            |link: &mut LinkedProject| link.local = "../other".into(),
        ] {
            let mut other = request.clone();
            change(other.link.as_mut().unwrap());
            assert!(other.target().is_none());
        }
    }
}

#[test]
fn only_the_chosen_pair_route_revision_path_and_position_can_answer_a_read() {
    let request = review("global/instructions/style.md");
    let pair = &request.destination.pair;
    let file = request.file;
    let read = FleetHomeCall::Read {
        file: Box::new(file.clone()),
        offset: 10,
    };
    let text = |file, offset| FleetHomeReport::Text {
        file,
        offset,
        text: "Final part".into(),
        more: false,
    };
    assert!(read.accepts(pair, &text(file.clone(), 10)));
    assert!(!read.accepts(&pair.reversed(), &text(file.clone(), 10)));
    assert!(!read.accepts(pair, &text(file.clone(), 0)));
    assert!(!read.accepts(pair, &FleetHomeReport::Removed { file: file.clone() }));
    for change in [
        |file: &mut HomeFile| file.offer.route = "R".repeat(43),
        |file: &mut HomeFile| file.offer.owner.pairing = "R".repeat(43),
        |file: &mut HomeFile| file.offer.selection.revision = "b".repeat(40),
        |file: &mut HomeFile| file.path = path("machine/local/instructions/style.md"),
        |file: &mut HomeFile| file.offer.selection.definitions[0].removed_at = Some("b".repeat(40)),
    ] {
        let mut other = file.clone();
        change(&mut other);
        assert!(!read.accepts(pair, &text(other, 10)));
    }
    let mut removed = file;
    removed.offer.selection.definitions[0].removed_at = Some("d".repeat(40));
    let deletion = FleetHomeCall::Read {
        file: Box::new(removed.clone()),
        offset: 0,
    };
    assert!(!deletion.accepts(pair, &text(removed.clone(), 0)));
    assert!(deletion.accepts(pair, &FleetHomeReport::Removed { file: removed }));
}

#[test]
fn the_wire_carries_only_the_selected_definitions_and_no_place_or_authority() {
    let request = review("project/there/project.json");
    let pair = request.destination.pair.reversed();
    let selection = request.file.offer.selection;
    let message = ClientRequest::Fleet(Box::new(FleetRequest::ShareHome {
        pair,
        selection,
        listen: request.destination.address,
    }));
    let raw = serde_json::to_value(&message).unwrap();
    assert_eq!(serde_json::from_value::<ClientRequest>(raw.clone()).unwrap(), message);
    for key in [
        "credentials",
        "path_override",
        "folder",
        "thread",
        "history",
        "permissions",
        "trusted_setup",
        "text",
    ] {
        for parent in ["", "/selection", "/selection/definitions/0"] {
            let mut invalid = raw.clone();
            invalid.pointer_mut(parent).unwrap()[key] = json!("private");
            assert!(serde_json::from_value::<ClientRequest>(invalid).is_err());
        }
    }
    for raw_path in [
        ".git/config",
        "project/there/../here/project.json",
        "global/.env",
        "/private",
    ] {
        let mut invalid = raw.clone();
        invalid["selection"]["definitions"][0]["path"] = json!(raw_path);
        assert!(serde_json::from_value::<ClientRequest>(invalid).is_err());
    }
}

proptest! {
    #[test]
    fn visible_escape_labels_cannot_alias_their_hidden_character(prefix in ".{0,32}", suffix in ".{0,32}", hidden in prop::sample::select(vec!['\r', '\0', '\u{202e}', '\u{200b}', '\u{feff}'])) {
        let actual = format!("{prefix}{hidden}{suffix}");
        let label = format!("{prefix}{}{suffix}", definition_preview(&hidden.to_string()));
        prop_assert_ne!(definition_preview(&actual), definition_preview(&label));
    }

    #[test]
    fn a_selection_is_bounded_and_each_path_has_one_meaning(ids in prop::collection::vec(0u8..32, 0..24)) {
        let selection = HomeSelection {
            revision: "a".repeat(40),
            definitions: ids.iter().enumerate().map(|(index, id)| SharedDefinition {
                path: path(&format!("global/instructions/file-{id}.md")),
                removed_at: (index % 2 == 0).then(|| "b".repeat(40)),
            }).collect(),
        };
        let distinct = ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id));
        prop_assert_eq!(selection.valid(), distinct && (1..=16).contains(&ids.len()));
    }
}

#[test]
fn the_comparison_must_explain_the_requested_change_and_identify_both_versions() {
    let request = review("global/instructions/style.md");
    let comparison = HomeReview {
        request: request.clone(),
        confirmation: "X".repeat(43),
        local_revision: Some("b".repeat(40)),
        local_text: Some("Saved here.".into()),
        incoming: Some("Incoming.".into()),
    };
    assert!(comparison.answers(&request));
    for change in [
        |reply: &mut HomeReview| reply.request.destination.address.set_port(1),
        |reply: &mut HomeReview| reply.request.file.offer.route = "R".repeat(43),
        |reply: &mut HomeReview| reply.confirmation = "yes".into(),
        |reply: &mut HomeReview| reply.local_revision = None,
        |reply: &mut HomeReview| reply.local_revision = Some("main".into()),
        |reply: &mut HomeReview| reply.incoming = None,
        |reply: &mut HomeReview| reply.incoming = Some(String::new()),
        |reply: &mut HomeReview| reply.incoming = Some("x".repeat(MAX_DEFINITION_BYTES + 1)),
    ] {
        let mut altered = comparison.clone();
        change(&mut altered);
        assert!(!altered.answers(&request));
    }
}

#[test]
fn even_a_full_offer_and_an_escaped_chunk_fit_in_an_authenticated_frame() {
    use crate::lever::{FleetCall, FleetReport};
    let request = review("global/instructions/style.md");
    let mut file = request.file;
    let pair = request.destination.pair;
    for id in 1..MAX_SHARED_DEFINITIONS {
        file.offer.selection.definitions.push(SharedDefinition {
            path: path(&format!(
                "machine/{}/instructions/{}-{id}.md",
                "a".repeat(64),
                "b".repeat(60)
            )),
            removed_at: Some("c".repeat(40)),
        });
    }
    let read = FleetCall::Home(FleetHomeCall::Read {
        file: Box::new(file.clone()),
        offset: 0,
    });
    let report = FleetReport::Home(Box::new(FleetHomeReport::Text {
        file,
        offset: 0,
        text: "\\".repeat(DEFINITION_CHUNK_BYTES),
        more: true,
    }));
    let body = serde_json::to_vec(&report).unwrap();
    assert!(body.len() <= 48 * 1024);
    let decoded = serde_json::from_slice::<FleetReport>(&body).unwrap();
    assert_eq!(decoded, report);
    assert!(read.accepts(&pair, &decoded));
    let body = serde_json::to_vec(&read).unwrap();
    assert_eq!(serde_json::from_slice::<FleetCall>(&body).unwrap(), read);
}
