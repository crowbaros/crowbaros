// SPDX-License-Identifier: MIT

use crate::{
    ErrorKind,
    appearance::{
        AppearancePaths, ThemePreviewArgs,
        library::{ColorChange, ThemeCreateArgs, WorkingTheme, open_theme},
    },
    dispatch::{format_human, run_json},
};
use crowbar_theme::{
    Appearance, builtin,
    color::Rgb,
    editing::{ColorPlan, Link, Role, measurements},
    extract::Study,
};
use proptest::prelude::*;
use serde_json::{Value, json};

const GUIDE: &str = include_str!("../../../../../../base/desktop/skills/crowbaros/system.md");

struct Desk {
    _home: tempfile::TempDir,
    paths: AppearancePaths,
}

impl Desk {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
        Self { _home: home, paths }
    }

    fn run(&self, act: &str, args: Value) -> Value {
        run_json("theme", act, args, &self.paths).unwrap().1
    }

    fn refuse(&self, act: &str, args: Value) -> crate::ActionError {
        run_json("theme", act, args, &self.paths).unwrap_err()
    }

    fn edit(&self, id: &str, change: Value) -> Value {
        let mut args = json!({"id":id,"expected_version":self.open(id).version()});
        args.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        self.run("edit", args)
    }

    fn open(&self, id: &str) -> WorkingTheme {
        open_theme(&self.paths, id).unwrap()
    }

    fn show(&self, id: &str) -> Value {
        self.run("show", json!({"id":id}))
    }

    fn assert_contrast_describes(&self, answer: &Value) {
        let id = answer["id"].as_str().unwrap();
        let shown = self.show(id);
        let contrast = &answer["contrast"];
        assert_eq!(contrast, &shown["contrast"]);
        assert_eq!(answer["version"], shown["version"]);
        let below: Vec<_> = measurements(&self.open(id).colors())
            .into_iter()
            .filter(|pair| !pair.contrast.passes())
            .map(|pair| (json!(pair.ink), json!(pair.ground), pair.selected))
            .collect();
        let pairs = contrast["pairs"].as_array().unwrap();
        let named: Vec<_> = pairs
            .iter()
            .map(|p| (p["foreground"].clone(), p["background"].clone(), p["selected"] == true))
            .collect();
        assert_eq!(named, below);
        assert!(pairs.iter().all(|p| p["ratio"].as_f64() < p["minimum"].as_f64()));
    }
}

fn assert_same_palette(one: &WorkingTheme, other: &WorkingTheme) {
    assert_eq!(one.appearance, other.appearance);
    assert_eq!(one.colors(), other.colors());
}

fn rows(colors: &[(Role, u32)]) -> Value {
    colors
        .iter()
        .map(|&(role, rgb)| json!({"role":role,"value":Rgb::from_color(rgb)}))
        .collect()
}

fn distinct_roles() -> impl Strategy<Value = Vec<(Role, u32)>> {
    proptest::sample::subsequence(Role::ALL, 1..=Role::ALL.len())
        .prop_shuffle()
        .prop_flat_map(|roles| {
            let count = roles.len();
            (Just(roles), proptest::collection::vec(0..=0xff_ffff_u32, count))
        })
        .prop_map(|(roles, values)| roles.into_iter().zip(values).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn roles_set_together_give_the_palette_they_give_one_by_one_in_any_order(
        (together, one_by_one) in distinct_roles().prop_flat_map(|c| (Just(c.clone()), Just(c).prop_shuffle())),
    ) {
        let desk = Desk::new();
        desk.run("create", json!({"name":"Palette"}));
        let mut apart = desk.open("palette");
        for (role, rgb) in one_by_one {
            apart.change_color(ColorChange::Set { role, value: Rgb::from_color(rgb) }).unwrap();
        }
        let answer = desk.edit("palette", json!({"colors":rows(&together)}));
        assert_same_palette(&desk.open("palette"), &apart);
        desk.assert_contrast_describes(&answer);
    }

    #[test]
    fn a_theme_created_with_colors_matches_one_created_and_then_edited(
        colors in distinct_roles(),
        copied in any::<bool>(),
        appearance in proptest::option::of(proptest::sample::select(Appearance::ALL.to_vec())),
        study in proptest::option::of(proptest::sample::select(Study::ALL.to_vec())),
        accent in proptest::option::of(0..=0xff_ffff_u32),
    ) {
        let desk = Desk::new();
        desk.run("create", json!({"name":"Origin","appearance":"light","colors":rows(&[(Role::Keyword, 0x6b_3a_12)])}));
        let base = json!({"from":copied.then_some("origin"),"appearance":appearance,"study":study,"accent":accent.map(Rgb::from_color)});
        let create = |name: &str, extra: Value| {
            let mut args = base.clone();
            args["name"] = json!(name);
            args["colors"] = extra;
            desk.run("create", args)
        };
        let answer = create("Together", rows(&colors));
        create("Apart", Value::Null);
        desk.edit("apart", json!({"colors":rows(&colors)}));
        let [together, apart] = ["together", "apart"].map(|id| desk.open(id));
        assert_same_palette(&together, &apart);
        desk.assert_contrast_describes(&answer);
    }
}

#[test]
fn one_faulty_color_refuses_the_whole_set_and_is_named() {
    let desk = Desk::new();
    desk.run("create", json!({"name":"Cove"}));
    let before = desk.show("cove");
    let version = &before["version"];
    let good = [
        json!({"role":"canvas","value":"#101820"}),
        json!({"role":"text","value":"#e6edf3"}),
    ];
    for (fault, role) in [
        (json!({"role":"canvsa","value":"#101820"}), "canvsa"),
        (json!({"role":"text","value":"#ffffff"}), "text"),
        (json!({"role":"text","value":"#e6edf3"}), "text"),
        (json!({"role":"muted","value":"#12"}), "muted"),
        (json!({"role":"muted","value":7}), "muted"),
        (json!({"role":"muted"}), "muted"),
    ] {
        for at in 0..=good.len() {
            let mut colors = good.to_vec();
            colors.insert(at, fault.clone());
            let edit = desk.refuse(
                "edit",
                json!({"id":"cove","expected_version":version,"name":"Bay","colors":colors}),
            );
            let create = desk.refuse("create", json!({"name":"Inlet","colors":colors}));
            for error in [edit, create] {
                assert_eq!(error.kind, ErrorKind::InvalidInput);
                assert!(error.message.contains(role), "{fault}: {}", error.message);
            }
        }
    }
    for refused in [
        json!({"colors":[]}),
        json!({"colors":good,"color":{"action":"correct"}}),
        json!({"colors":good,"color":{"action":"set","role":"muted","value":"#93a4b3"}}),
    ] {
        let mut args = json!({"id":"cove","expected_version":version});
        args.as_object_mut()
            .unwrap()
            .extend(refused.as_object().unwrap().clone());
        assert_eq!(desk.refuse("edit", args).kind, ErrorKind::InvalidInput);
    }
    let stale = desk.refuse(
        "edit",
        json!({"id":"cove","expected_version":"0".repeat(16),"colors":good}),
    );
    assert_eq!(stale.kind, ErrorKind::Conflict);
    assert_eq!(desk.show("cove"), before);
    assert_eq!(desk.refuse("show", json!({"id":"inlet"})).kind, ErrorKind::InvalidInput);
}

#[test]
fn colors_follow_the_other_choices_and_reach_the_wallpaper_drawn_in_the_same_edit() {
    let desk = Desk::new();
    desk.run("create", json!({"name":"Shoal"}));
    let answer = desk.edit(
        "shoal",
        json!({"appearance":"light","study":"muted","accent":"#335577","generate":{"generator":"waves","seed":3},
            "colors":[{"role":"canvas","value":"#fafbf0"},{"role":"accent","value":"#0a5c4a"}]}),
    );
    assert_eq!(answer["appearance"], "light");
    assert_eq!(answer["backgrounds"], json!(["waves-3.cbart"]));
    let shown = desk.show("shoal");
    assert_eq!(shown["roles"]["canvas"]["value"], "#fafbf0");
    let art = &shown["recipes"]["waves-3.cbart"];
    assert_eq!(art["settings"]["seed"], 3);
    assert_eq!(art["colors"]["canvas"], "#fafbf0");
    assert_eq!(art["colors"]["accent"], "#0a5c4a");
}

#[test]
fn a_saved_theme_says_which_pairs_are_below_target() {
    let desk = Desk::new();
    let args = json!({"name":"Mist","colors":[{"role":"text","value":"#3a4650"}]});
    let (id, answer) = run_json("theme", "create", args, &desk.paths).unwrap();
    let text = format_human(id, &answer);
    assert!(text.contains("Saved Mist (mist) · Dark · version "), "{text}");
    assert!(text.contains("text on canvas · "), "{text}");
    assert!(text.contains("text on selected canvas · "), "{text}");
    let (id, answer) = run_json("theme", "create", json!({"name":"Clear"}), &desk.paths).unwrap();
    assert_eq!(answer["contrast"], json!({"failing":0,"remaining":0,"pairs":[]}));
    assert!(!format_human(id, &answer).contains("Below target"));
}

#[test]
fn a_copy_keeps_its_palette_when_roles_are_set_and_loses_it_to_another_sample_tone_or_study() {
    let desk = Desk::new();
    let palette = [(Role::Canvas, 0x2e_34_40), (Role::Keyword, 0x88_c0_d0)];
    desk.run("create", json!({"name":"Origin","colors":rows(&palette)}));
    let copy = |name: &str, change: Value| {
        let mut args = json!({"name":name,"from":"origin"});
        args.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let id = desk.run("create", args)["id"].as_str().unwrap().to_owned();
        desk.show(&id)["roles"].clone()
    };
    let adapted = copy("Adapted", json!({"colors":[{"role":"accent","value":"#e07030"}]}));
    assert_eq!(adapted["canvas"]["value"], "#2e3440");
    assert_eq!(adapted["accent"]["value"], "#e07030");
    assert_eq!(adapted["keyword"], json!({"value":"#88c0d0","link":"custom"}));
    for (name, change) in [
        ("Sampled", json!({"accent":"#e07030"})),
        ("Toned", json!({"appearance":"light"})),
        ("Studied", json!({"study":"muted"})),
    ] {
        assert_ne!(copy(name, change)["canvas"]["value"], "#2e3440", "{name}");
    }
}

#[test]
fn a_shipped_theme_reads_well_after_its_tone_changes_and_keeps_what_the_same_edit_sets() {
    let desk = Desk::new();
    for theme in builtin::builtin_themes() {
        let opened = WorkingTheme::from_palette(theme.name, theme.appearance, theme.colors, None);
        let mut switched = opened.clone();
        switched.appearance = theme.appearance.opposite();
        assert_eq!(switched.contrast().failing, 0, "{}", theme.id);
        assert_eq!(switched.link(Role::Focus), Link::Linked);
        switched.appearance = theme.appearance;
        assert_eq!(switched.colors(), opened.colors(), "{}", theme.id);
    }
    let night = builtin::builtin_theme("tokyo-night").unwrap().colors;
    desk.paths
        .theme_store()
        .save_custom_theme("Night", night, Appearance::Dark, &[])
        .unwrap();
    for change in [json!({}), json!({"study":"muted"}), json!({"accent":"#335577"})] {
        desk.run("create", json!({"name":"Fjord","from":"night"}));
        let mut args = change;
        args["appearance"] = json!("light");
        args["colors"] = rows(&[(Role::Focus, 0x10_20_30)]);
        let edited = desk.edit("fjord", args);
        assert_eq!(edited["contrast"]["failing"], 0);
        let roles = desk.show("fjord")["roles"].clone();
        assert_eq!(roles["focus"], json!({"value":"#102030","link":"custom"}));
        assert_eq!(roles["ansi1"]["value"], roles["danger"]["value"]);
        let version = &edited["version"];
        desk.run("delete", json!({"id":"fjord","expected_version":version}));
    }
}

#[test]
fn a_saved_color_follows_its_source_again_and_one_without_a_source_is_refused() {
    let desk = Desk::new();
    for &role in Role::ALL {
        desk.run("create", json!({"name":"Lagoon","colors":rows(&[(role, 0x9a_c0_30)])}));
        let before = desk.show("lagoon");
        let relink = json!({"action":"relink","role":role});
        if ColorPlan::default().follows(role).is_some() {
            assert_eq!(before["roles"][role.to_string()]["link"], "custom", "{role}");
            desk.edit("lagoon", json!({"color":relink}));
            desk.run("create", json!({"name":"Plain"}));
            assert_same_palette(&desk.open("lagoon"), &desk.open("plain"));
            desk.run(
                "delete",
                json!({"id":"plain","expected_version":desk.open("plain").version()}),
            );
        } else {
            let error = desk.refuse(
                "edit",
                json!({"id":"lagoon","expected_version":before["version"],"color":relink}),
            );
            assert_eq!(error.kind, ErrorKind::InvalidInput);
            assert_eq!(error.message, format!("{role} follows no other color. Set it instead."));
            assert_eq!(desk.show("lagoon"), before);
        }
        desk.run(
            "delete",
            json!({"id":"lagoon","expected_version":desk.open("lagoon").version()}),
        );
    }
}

#[test]
fn a_requested_study_or_accent_gives_a_new_palette_even_if_it_is_the_one_shown() {
    let desk = Desk::new();
    desk.run("create", json!({"name":"Sea","accent":"#2266aa"}));
    let natural = desk.open("sea");
    let muted = desk.edit("sea", json!({"study":"muted"}));
    let accent = desk.show("sea")["roles"]["accent"]["value"].clone();
    let back = desk.edit("sea", json!({"study":"natural"}));
    assert_ne!(back["version"], muted["version"]);
    let expected = Study::Natural.palette(
        accent
            .as_str()
            .map(|hex| crowbar_theme::parse_hex(hex).unwrap())
            .unwrap(),
        Appearance::Dark,
    );
    assert_eq!(desk.open("sea").colors(), expected);
    assert_ne!(desk.open("sea").colors(), natural.colors());
    let nord = builtin::nord().colors;
    let store = desk.paths.theme_store();
    store
        .save_custom_theme("Fjord", nord.clone(), Appearance::Dark, &[])
        .unwrap();
    for (name, change) in [
        ("Studied", json!({"study":"natural"})),
        ("Sampled", json!({"accent":Rgb::from_color(nord.accent)})),
    ] {
        let mut args = change;
        args["name"] = json!(name);
        args["from"] = json!("fjord");
        let created = desk.run("create", args);
        let shown = desk.show(created["id"].as_str().unwrap());
        assert_ne!(
            shown["roles"]["canvas"]["value"],
            json!(Rgb::from_color(nord.canvas)),
            "{name}"
        );
    }
}

#[test]
fn colors_keep_their_form_when_the_arguments_are_written_again() {
    let args =
        json!({"name":"Dune","colors":[{"role":"canvas","value":"#101820"},{"role":"on-accent","value":"#000000"}]});
    let parsed: ThemeCreateArgs = serde_json::from_value(args.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap()["colors"], args["colors"]);
}

#[test]
fn the_shipped_guide_designs_a_readable_theme_with_its_own_examples() {
    let section = GUIDE
        .split_once("## Designing a theme\n")
        .and_then(|(_, rest)| rest.split_once("\n## "))
        .unwrap()
        .0;
    let examples: Vec<Value> = section
        .split("```json\n")
        .skip(1)
        .map(|block| serde_json::from_str(block.split("```").next().unwrap()).unwrap())
        .collect();
    let [create, edit, preview] = examples.as_slice() else {
        panic!("expected three examples, found {}", examples.len());
    };
    let desk = Desk::new();
    let created = desk.run("create", create.clone());
    assert_eq!(created["contrast"]["failing"], 0);
    let recolored = json!({"name":"Orange Harbor","from":created["id"],"colors":rows(&[(Role::Accent, 0xff_88_44)])});
    let recolored = desk.run("create", recolored);
    let roles = desk.show(recolored["id"].as_str().unwrap())["roles"].clone();
    let before = desk.show(created["id"].as_str().unwrap())["roles"].clone();
    for role in ["focus", "keyword", "selection"] {
        assert_eq!(before[role]["link"], "linked", "{role}");
        assert_eq!(roles[role]["link"], "linked", "{role}");
        assert_ne!(roles[role]["value"], before[role]["value"], "{role}");
    }
    let mut edit = edit.clone();
    assert_eq!(desk.refuse("edit", edit.clone()).kind, ErrorKind::Conflict);
    edit["expected_version"] = created["version"].clone();
    let finished = desk.run("edit", edit);
    assert_eq!(finished["backgrounds"], json!(["landscape-7.cbart"]));
    let preview: ThemePreviewArgs = serde_json::from_value(preview.clone()).unwrap();
    assert_eq!(preview.id, finished["id"]);

    let independent = section
        .split_once("These roles follow no other: ")
        .and_then(|(_, rest)| rest.split_once('.'))
        .unwrap()
        .0;
    let named: Vec<&str> = independent.split('`').skip(1).step_by(2).collect();
    let expected: Vec<String> = Role::ALL
        .iter()
        .filter(|&&role| ColorPlan::default().follows(role).is_none())
        .map(ToString::to_string)
        .collect();
    assert_eq!(named, expected);

    let actions = crate::describe::describe().actions;
    let words: Vec<&str> = section.split('`').skip(1).step_by(2).collect();
    for tool in words
        .iter()
        .filter(|w| w.starts_with("theme_") || w.starts_with("apps_"))
    {
        assert!(
            actions.iter().any(|a| format!("{}_{}", a.thing, a.act) == *tool),
            "{tool}"
        );
    }
}
