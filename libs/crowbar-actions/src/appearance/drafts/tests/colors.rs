// SPDX-License-Identifier: MIT

use crate::{
    ErrorKind,
    appearance::{
        AppearancePaths, ThemePreviewArgs,
        drafts::{ColorChange, Draft, ThemeCreateArgs, open_draft},
    },
    dispatch::{format_human, run_json},
};
use crowbar_theme::{
    Appearance,
    color::Rgb,
    editing::{ColorPlan, Role, measurements},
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
        let mut args = json!({"id":id,"expected_revision":open_draft(&self.paths, id).unwrap().revision()});
        args.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        self.run("edit", args)
    }

    fn report(&self, id: &str) -> Value {
        self.run("drafts", json!({"colors":id}))["colors"].clone()
    }

    fn assert_contrast_describes(&self, answer: &Value) {
        let id = answer["id"].as_str().unwrap();
        let report = self.report(id);
        let contrast = &answer["contrast"];
        assert_eq!(contrast["failing"], report["failing"]);
        assert_eq!(contrast["remaining"], report["remaining"]);
        let below: Vec<_> = measurements(&open_draft(&self.paths, id).unwrap().colors())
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

fn assert_same_palette(one: &Draft, other: &Draft) {
    assert_eq!(one.plan, other.plan);
    assert_eq!(one.variant, other.variant);
    for tone in Appearance::ALL {
        assert_eq!(one.colors_for(tone), other.colors_for(tone));
    }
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
        locked in proptest::sample::select(Role::ALL),
        paired in any::<bool>(),
    ) {
        let desk = Desk::new();
        desk.run("create", json!({"name":"Palette"}));
        if !together.iter().any(|(role, _)| *role == locked) {
            desk.edit("palette", json!({"color":{"action":"lock","role":locked}}));
        }
        if paired {
            desk.edit("palette", json!({"color":{"action":"companion"}}));
        }
        let mut apart = open_draft(&desk.paths, "palette").unwrap();
        let before = apart.revision();
        for (role, rgb) in one_by_one {
            apart.change_color(ColorChange::Set { role, value: Rgb::from_color(rgb) }).unwrap();
        }
        let answer = desk.edit("palette", json!({"colors":rows(&together)}));
        prop_assert_eq!(&answer["revision"], &json!(before + 1));
        assert_same_palette(&open_draft(&desk.paths, "palette").unwrap(), &apart);
        desk.assert_contrast_describes(&answer);
    }

    #[test]
    fn a_draft_created_with_colors_matches_one_created_and_then_edited(
        colors in distinct_roles(),
        copied in any::<bool>(),
        variant in proptest::option::of(proptest::sample::select(Appearance::ALL.to_vec())),
        study in proptest::option::of(proptest::sample::select(Study::ALL.to_vec())),
        accent in proptest::option::of(0..=0xff_ffff_u32),
    ) {
        let desk = Desk::new();
        desk.run("create", json!({"name":"Source","variant":"warm-paper","colors":rows(&[(Role::Keyword, 0x6b_3a_12)])}));
        desk.run("save", json!({"id":"source","expected_revision":1,"name":"Origin"}));
        let base = json!({"from":copied.then_some("origin"),"variant":variant,"study":study,"accent":accent.map(Rgb::from_color)});
        let create = |name: &str, extra: Value| {
            let mut args = base.clone();
            args["name"] = json!(name);
            args["colors"] = extra;
            desk.run("create", args)
        };
        let answer = create("Together", rows(&colors));
        prop_assert_eq!(&answer["revision"], &json!(1));
        create("Apart", Value::Null);
        desk.edit("apart", json!({"colors":rows(&colors)}));
        let [together, apart] = ["together", "apart"].map(|id| open_draft(&desk.paths, id).unwrap());
        assert_same_palette(&together, &apart);
        desk.assert_contrast_describes(&answer);
    }
}

#[test]
fn one_faulty_color_refuses_the_whole_set_and_is_named() {
    let desk = Desk::new();
    desk.run("create", json!({"name":"Cove"}));
    desk.edit("cove", json!({"color":{"action":"lock","role":"on-accent"}}));
    let before = desk.report("cove");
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
                json!({"id":"cove","expected_revision":2,"name":"Bay","colors":colors}),
            );
            let create = desk.refuse("create", json!({"name":"Inlet","colors":colors}));
            for error in [edit, create] {
                assert_eq!(error.kind, ErrorKind::InvalidInput);
                assert!(error.message.contains(role), "{fault}: {}", error.message);
            }
        }
    }
    let mut locked = good.to_vec();
    locked.push(json!({"role":"on-accent","value":"#000000"}));
    let error = desk.refuse("edit", json!({"id":"cove","expected_revision":2,"colors":locked}));
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    assert!(error.message.contains("on-accent"), "{}", error.message);
    for refused in [
        json!({"colors":[]}),
        json!({"colors":good,"color":{"action":"companion"}}),
        json!({"colors":good,"color":{"action":"set","role":"muted","value":"#93a4b3"}}),
    ] {
        let mut args = json!({"id":"cove","expected_revision":2});
        args.as_object_mut()
            .unwrap()
            .extend(refused.as_object().unwrap().clone());
        assert_eq!(desk.refuse("edit", args).kind, ErrorKind::InvalidInput);
    }
    let stale = desk.refuse("edit", json!({"id":"cove","expected_revision":1,"colors":good}));
    assert_eq!(stale.kind, ErrorKind::Conflict);
    let page = desk.run("drafts", json!({}));
    assert_eq!(page["drafts"].as_array().unwrap().len(), 1);
    assert_eq!(page["drafts"][0]["name"], "Cove");
    assert_eq!(page["drafts"][0]["revision"], 2);
    assert_eq!(desk.report("cove"), before);
}

#[test]
fn colors_follow_the_other_choices_and_reach_the_wallpaper_drawn_in_the_same_edit() {
    let desk = Desk::new();
    desk.run("create", json!({"name":"Shoal"}));
    let answer = desk.edit(
        "shoal",
        json!({"variant":"light","study":"muted","accent":"#335577","generate":{"generator":"waves","seed":3},
            "colors":[{"role":"canvas","value":"#fafbf0"},{"role":"accent","value":"#0a5c4a"}]}),
    );
    assert_eq!(answer["variant"], "light");
    assert_eq!(answer["accent"], "#335577");
    assert_eq!(
        desk.report("shoal")["roles"]["canvas"],
        json!({"value":"#fafbf0","link":"custom"})
    );
    let art = desk.run("drafts", json!({"wallpapers":"shoal"}));
    assert_eq!(art["wallpapers"][0]["colors"]["canvas"], "#fafbf0");
    assert_eq!(art["wallpapers"][0]["colors"]["accent"], "#0a5c4a");
}

#[test]
fn a_saved_draft_says_which_pairs_are_below_target() {
    let desk = Desk::new();
    let args = json!({"name":"Mist","colors":[{"role":"text","value":"#3a4650"}]});
    let (id, answer) = run_json("theme", "create", args, &desk.paths).unwrap();
    let text = format_human(id, &answer);
    assert!(text.contains("Saved draft mist"), "{text}");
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
    desk.run("create", json!({"name":"Source","colors":rows(&palette)}));
    desk.run("save", json!({"id":"source","expected_revision":1,"name":"Origin"}));
    let copy = |name: &str, change: Value| {
        let mut args = json!({"name":name,"from":"origin"});
        args.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let id = desk.run("create", args)["id"].as_str().unwrap().to_owned();
        desk.report(&id)["roles"].clone()
    };
    let adapted = copy("Adapted", json!({"colors":[{"role":"accent","value":"#e07030"}]}));
    assert_eq!(adapted["canvas"]["value"], "#2e3440");
    assert_eq!(adapted["accent"]["value"], "#e07030");
    assert_eq!(adapted["keyword"], json!({"value":"#88c0d0","link":"custom"}));
    for (name, change) in [
        ("Sampled", json!({"accent":"#e07030"})),
        ("Toned", json!({"variant":"light"})),
        ("Studied", json!({"study":"muted"})),
    ] {
        assert_ne!(copy(name, change)["canvas"]["value"], "#2e3440", "{name}");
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
    assert_eq!(desk.run("create", create.clone())["contrast"]["failing"], 0);
    let finished = desk.run("edit", edit.clone());
    assert_eq!(finished["pictures"], 1);
    let preview: ThemePreviewArgs = serde_json::from_value(preview.clone()).unwrap();
    assert_eq!(preview.id, finished["id"]);
    assert_eq!(json!(preview.draft.unwrap().expected_revision), finished["revision"]);

    let independent = section
        .split_once("These roles follow no other: ")
        .and_then(|(_, rest)| rest.split_once('.'))
        .unwrap()
        .0;
    let named: Vec<&str> = independent.split('`').skip(1).step_by(2).collect();
    let expected: Vec<String> = Role::ALL
        .iter()
        .filter(|&&role| ColorPlan::default().follows(Appearance::Dark, role).is_none())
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
