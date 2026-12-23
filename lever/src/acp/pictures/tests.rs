use super::*;
use agent_client_protocol_schema::v1::{ToolCallUpdate, ToolCallUpdateFields};
use serde_json::json;

fn update(fields: Value) -> ToolCallUpdateFields {
    let mut call = json!({"toolCallId":"r1"});
    call.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    serde_json::from_value::<ToolCallUpdate>(call).unwrap().fields
}

fn hear(facts: &mut CallFacts, fields: Value) -> Vec<ViewedImage> {
    let fields = update(fields);
    let content = fields.content.unwrap_or_default();
    facts.learn(
        fields.title.as_deref(),
        fields.kind,
        fields.locations.as_deref().unwrap_or_default(),
        fields.raw_input.as_ref(),
        &content,
    );
    facts.pictures(fields.status, content)
}

fn told(updates: &[Value]) -> Vec<Vec<ViewedImage>> {
    let mut facts = CallFacts::default();
    updates.iter().map(|fields| hear(&mut facts, fields.clone())).collect()
}

fn seen(path: Option<&str>, data: Option<&str>) -> ViewedImage {
    ViewedImage {
        path: path.map(PathBuf::from),
        data_base64: data.map(str::to_owned),
    }
}

fn image(data: &str) -> Value {
    json!({"type":"content","content":{"type":"image","mimeType":"image/png","data":data}})
}

const KINDS: [&str; 10] = [
    "read",
    "edit",
    "delete",
    "move",
    "search",
    "execute",
    "think",
    "fetch",
    "switch_mode",
    "other",
];

#[test]
fn returned_pictures_come_in_order_and_everything_else_is_passed_over() {
    let said = told(&[
        json!({"title":"other_snap","kind":"other","status":"completed","content":[
            {"type":"content","content":{"type":"text","text":"here"}},
            image("first"),
            {"type":"content","content":{"type":"image","mimeType":"image/png"}},
            image(""),
            {"type":"content","content":{"type":"audio","mimeType":"audio/wav","data":"sound"}},
            {"type":"content","content":{"type":"resource","resource":{"uri":"x://1","mimeType":"image/webp","blob":"second"}}},
            {"type":"content","content":{"type":"resource","resource":{"uri":"x://2","mimeType":"application/pdf","blob":"pdf"}}},
            {"type":"content","content":{"type":"resource","resource":{"uri":"x://3","blob":"unknown"}}},
            {"type":"content","content":{"type":"resource","resource":{"uri":"x://4","mimeType":"image/svg+xml","text":"<svg/>"}}},
            {"type":"diff","path":"/work/a.png","newText":""}
        ]}),
    ]);
    assert_eq!(said, [vec![seen(None, Some("first")), seen(None, Some("second"))]]);
}

#[test]
fn a_call_reports_at_most_the_pictures_an_act_can_hold() {
    for count in [1, MAX_IMAGES_IN_ACT - 1, MAX_IMAGES_IN_ACT, MAX_IMAGES_IN_ACT + 1, 40] {
        let content: Vec<_> = (0..count).map(|n| image(&format!("p{n}"))).collect();
        let said = told(&[json!({"title":"other_snap","status":"completed","content":content})]);
        assert_eq!(said[0].len(), count.min(MAX_IMAGES_IN_ACT));
        assert_eq!(said[0][0], seen(None, Some("p0")));
    }
}

#[test]
fn only_a_read_reports_a_file_and_only_one_that_can_be_a_picture() {
    for kind in KINDS {
        for (path, picture) in [
            ("/work/a.png", true),
            ("/work/a.PNG", true),
            ("/work/a.jpg", true),
            ("/work/a.jpeg", true),
            ("/work/a.webp", true),
            ("/work/a.gif", false),
            ("/work/a.rs", false),
            ("/work/png", false),
            ("/work", false),
            ("a.png", false),
            ("~/a.png", false),
        ] {
            let said = told(&[json!({"title":"File","kind":kind,"status":"completed","locations":[{"path":path}]})]);
            let wanted = if kind == "read" && picture {
                vec![seen(Some(path), None)]
            } else {
                Vec::new()
            };
            assert_eq!(said, [wanted], "{kind} {path}");
        }
    }
}

#[test]
fn returned_bytes_carry_the_file_of_a_read_whatever_its_name() {
    for kind in KINDS {
        for path in ["/work/a.png", "/work/link", "/work/pages.pdf"] {
            let said = told(&[json!({"title":"File","kind":kind,"status":"completed",
                "locations":[{"path":path}],"content":[image("bytes")]})]);
            let file = (kind == "read").then_some(path);
            assert_eq!(said, [[seen(file, Some("bytes"))]], "{kind} {path}");
        }
    }
}

#[test]
fn a_relative_path_comes_with_returned_bytes_and_never_alone() {
    let path = "../work/a.png";
    for said in [json!({"locations":[{"path":path}]}), json!({"rawInput":{"path":path}})] {
        for (content, wanted) in [
            (json!([image("bytes")]), vec![seen(Some(path), Some("bytes"))]),
            (json!([]), Vec::new()),
        ] {
            let mut read = json!({"title":"File","kind":"read","status":"completed","content":content});
            read.as_object_mut().unwrap().extend(said.as_object().unwrap().clone());
            assert_eq!(told(&[read]), [wanted]);
        }
    }
    let absolute = json!({"title":"File","kind":"read","status":"completed","content":[image("bytes")],
        "locations":[{"path":"a.png"}],"rawInput":{"path":"/work/a.png"}});
    assert_eq!(told(&[absolute]), [[seen(Some("/work/a.png"), Some("bytes"))]]);
}

#[test]
fn the_file_is_the_first_place_that_names_one() {
    let link = |uri: &str| json!({"type":"content","content":{"type":"resource_link","name":"a","uri":uri}});
    for (said, file) in [
        (
            json!({"locations":[{"path":"/1.png"},{"path":"/2.png"}],"rawInput":{"path":"/3.png"}}),
            Some("/1.png"),
        ),
        (
            json!({"rawInput":{"path":"/3.png"},"content":[link("file:///4.png")]}),
            Some("/3.png"),
        ),
        (json!({"rawInput":{"filePath":"/3.png"}}), Some("/3.png")),
        (json!({"rawInput":{"AbsolutePath":"/3.png"}}), Some("/3.png")),
        (json!({"rawInput":{"Path":"/3.png"}}), Some("/3.png")),
        (json!({"rawInput":"/3.png"}), None),
        (json!({"rawInput":{"command":"/3.png"}}), None),
        (json!({"content":[link("file:///my%20shot.png")]}), Some("/my shot.png")),
        (json!({"content":[link("file://elsewhere/4.png")]}), None),
        (json!({"content":[link("https://example.org/4.png")]}), None),
    ] {
        let mut read = json!({"title":"File","kind":"read","status":"completed"});
        read.as_object_mut().unwrap().extend(said.as_object().unwrap().clone());
        let wanted: Vec<_> = file.map(|file| seen(Some(file), None)).into_iter().collect();
        assert_eq!(told(&[read]), [wanted], "{said}");
    }
}

#[test]
fn a_file_is_reported_once_and_later_bytes_bring_it_along() {
    let start = json!({"title":"read","kind":"read","status":"pending","locations":[],"rawInput":{}});
    let running = json!({"title":"read","kind":"read","status":"in_progress",
        "locations":[{"path":"/work/a.png"}],"rawInput":{"path":"/work/a.png"}});
    let bare = json!({"status":"completed"});
    let bytes = json!({"status":"completed","content":[image("bytes")]});
    let file = vec![seen(Some("/work/a.png"), None)];
    let both = vec![seen(Some("/work/a.png"), Some("bytes"))];
    assert_eq!(
        told(&[start.clone(), running.clone(), running.clone(), bare.clone()]),
        [vec![], file.clone(), vec![], vec![]]
    );
    assert_eq!(
        told(&[start, running.clone(), bytes.clone()]),
        [vec![], file, both.clone()]
    );
    let mut early = running;
    early["content"] = json!([image("bytes")]);
    assert_eq!(told(&[early, bare]), [both, vec![]]);
}

#[test]
fn a_call_that_turns_out_to_be_levers_takes_back_what_it_reported() {
    let mut facts = CallFacts::default();
    let mut report = |fields: Value| {
        let fields = update(fields);
        let content = fields.content.unwrap_or_default();
        facts.learn(
            fields.title.as_deref(),
            fields.kind,
            &[],
            fields.raw_input.as_ref(),
            &content,
        );
        facts.report(fields.status, content)
    };
    let early = json!({"title":"snap","kind":"execute","status":"in_progress","content":[image("bytes")]});
    let named = json!({"status":"completed","rawInput":{"ServerName":"crowbar"},"content":[image("bytes")]});
    assert_eq!(report(json!({"title":"snap","status":"pending"})), None);
    assert_eq!(report(early), Some(vec![seen(None, Some("bytes"))]));
    assert_eq!(report(named.clone()), Some(Vec::new()));
    assert_eq!(report(named), None);
}

#[test]
fn a_failed_call_reports_nothing() {
    for status in ["pending", "in_progress", "completed", "failed"] {
        let said = told(&[json!({"title":"File","kind":"read","status":status,
            "locations":[{"path":"/work/a.png"}],"content":[image("bytes")]})]);
        assert_eq!(said[0].is_empty(), status == "failed", "{status}");
    }
}

#[test]
fn a_tool_on_levers_server_never_reports_a_picture() {
    let picture =
        json!({"status":"completed","kind":"read","locations":[{"path":"/work/a.png"}],"content":[image("bytes")]});
    for tool in [
        "capture_window",
        "capture",
        "zoom",
        "read_clipboard",
        "click",
        "wait",
        "generate_image",
        "apps_start",
    ] {
        for title in [
            format!("crowbar_{tool}"),
            format!("Crowbar: {tool}"),
            format!("mcp__crowbar__{tool}"),
            format!("Run crowbar_{tool}"),
            format!("Run mcp__crowbar__{tool}"),
        ] {
            assert_eq!(told(&[json!({"title":title}), picture.clone()]), [[], []], "{title}");
            assert_eq!(
                told(&[json!({"title":title}), json!({"title":"Done"}), picture.clone()]),
                [[], [], []],
                "{title}"
            );
        }
        for server in ["crowbar", "crowbar_0123456789ab"] {
            let named = json!({"title":format!("MCP Tool {tool}"),"kind":"execute",
                "rawInput":{"ServerName":server,"ToolName":tool,"Arguments":{}}});
            assert_eq!(told(&[named, picture.clone()]), [[], []], "{server} {tool}");
        }
    }
    for title in [
        "other_snap",
        "Run other_snap",
        "crowbars_snap",
        "Read crowbar-notes/shot.png",
        "crowbar-notes/shot.png",
        "MCP Tool snap",
    ] {
        assert_eq!(told(&[json!({"title":title}), picture.clone()])[1].len(), 1, "{title}");
    }
}

#[test]
fn a_call_nobody_named_reports_nothing_until_it_is_named() {
    let bytes = json!({"status":"completed","content":[image("bytes")]});
    assert_eq!(told(std::slice::from_ref(&bytes)), [[]]);
    for title in ["", " ", "tool", "Act", "mcp"] {
        assert_eq!(told(&[json!({"title":title}), bytes.clone()]), [[], []], "{title}");
    }
    assert_eq!(
        told(&[json!({"title":"tool"}), json!({"title":"other_snap"}), bytes])[2].len(),
        1
    );
}
