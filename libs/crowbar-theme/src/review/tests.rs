// SPDX-License-Identifier: MIT
use super::*;
use crate::{ActiveTheme, Appearance, BUILTIN_THEME_IDS, builtin, render_foot_ini};

#[test]
fn the_same_fixed_workspace_covers_the_apps_shell_and_interaction_states() {
    assert_eq!(
        SCENES.iter().map(|s| s.title).collect::<Vec<_>>(),
        [
            "Files",
            "Editor",
            "Terminal",
            "Studio Settings",
            "Notifications",
            "Agent drawer",
            "Bar",
            "Dock",
            "Launcher",
            "Viewer",
            "Monitor",
            "Calculator",
            "Packages",
            "Theme Studio",
            "Lever Settings",
            "Chromium",
            "mpv",
        ]
    );
    for frame in [Frame::Active, Frame::Inactive, Frame::Shell] {
        assert!(SCENES.iter().any(|s| s.frame == frame));
    }
    let rows: Vec<_> = SCENES.iter().flat_map(|scene| scene.rows.iter().copied()).collect();
    assert!(rows.iter().any(|row| matches!(row, Sample::Hover(_))));
    assert!(rows.iter().any(|row| matches!(row, Sample::Disabled(_))));
    let editor = SCENES.iter().find(|scene| scene.title == "Theme Studio").unwrap();
    assert!(editor.rows.contains(&Sample::Disabled("Save draft")));
    assert!(rows.iter().any(|row| matches!(row, Sample::Focused(_))));
    assert!(
        rows.iter()
            .any(|row| matches!(row, Sample::Selected(label) if label.len() > 64))
    );
    assert!(rows.iter().any(|row| matches!(row, Sample::LightPage(_))));
    assert!(rows.iter().any(|row| matches!(row, Sample::DarkPage(_))));
    assert!(rows.contains(&Sample::Ansi));
    assert!(rows.contains(&Sample::Button("Stop")));
    let samples = |title| SCENES.iter().find(|scene| scene.title == title).unwrap().rows;
    let terminal = samples("Terminal");
    assert!(terminal.contains(&Sample::Terminal("$ wc -l readings.csv")));
    assert!(terminal.contains(&Sample::TerminalSelection("128 readings.csv")));
    let thread = samples("Agent drawer");
    assert!(thread.contains(&Sample::Muted("You  ·  Check the tide tables for missing days.")));
    assert!(thread.contains(&Sample::Text("Agent  ·  I found one gap in the March readings.")));
    let notifications = samples("Notifications");
    assert!(notifications.contains(&Sample::Status(Status::Success, NOTIFICATION)));
    assert!(
        notifications
            .iter()
            .any(|row| matches!(row, Sample::Text(body) if body.len() > 64))
    );
    assert!(
        rows.iter()
            .any(|row| matches!(row, Sample::Button(label) if label.len() > 36))
    );
    let source: Vec<String> = rows
        .iter()
        .filter_map(|row| match row {
            Sample::Code(tokens) | Sample::ActiveCode(tokens) => Some(tokens.iter().map(|(_, word)| *word).collect()),
            _ => None,
        })
        .collect();
    assert_eq!(
        source,
        [
            "// First reading after sunrise",
            "let station = \"North pier\";",
            "let depth = 12.5;"
        ]
    );
}

fn marked_code(role: crate::editing::Role) -> Vec<&'static str> {
    SCENES
        .iter()
        .flat_map(|scene| scene.rows)
        .filter_map(|row| match row {
            Sample::Code(tokens) | Sample::ActiveCode(tokens) => Some(*tokens),
            _ => None,
        })
        .flatten()
        .filter_map(|(syntax, text)| syntax.marks(text, role).then_some(*text))
        .collect()
}

#[test]
fn marked_keywords_and_punctuation_exclude_surrounding_spaces() {
    use crate::editing::Role;

    assert_eq!(marked_code(Role::Keyword), ["let", "let"]);
    assert_eq!(marked_code(Role::Punctuation), ["=", ";", "=", ";"]);
}

#[test]
fn marking_plain_code_targets_identifiers_without_marking_spaces() {
    use crate::editing::Role;

    assert!(!Sample::Code(&[(Syntax::Plain, " ")]).marks(Role::Text));
    assert_eq!(marked_code(Role::Text), ["station", "depth"]);
}

fn pair<'a>(checks: &'a [Contrast], role: &str, ground: &str) -> &'a Contrast {
    let mut matches = checks.iter().filter(|p| p.role == role && p.ground == ground);
    let result = matches.next().unwrap_or_else(|| panic!("Missing {role} on {ground}"));
    assert!(matches.next().is_none(), "Repeated {role} on {ground}");
    result
}

#[test]
fn every_variant_measures_text_edges_selection_status_and_code_on_their_actual_grounds() {
    let palettes = variants().collect::<Vec<_>>();
    assert_eq!(palettes.len(), BUILTIN_THEME_IDS.len() + 1);
    assert_eq!(palettes.last().unwrap().colors, ThemeColors::studio_neutral());
    assert!(palettes.last().unwrap().studio);
    for Variant { name, colors: c, .. } in &palettes {
        let results = checks(c);
        assert_eq!(results, checks(c), "{name}");
        for (ground, bg, selected) in [
            ("canvas", c.canvas, "canvas selection"),
            ("surface", c.surface, "surface selection"),
            ("elevated", c.surface_elevated, "elevated selection"),
        ] {
            for (role, fg) in [
                ("Text", c.text),
                ("Muted", c.muted),
                ("Success", c.success),
                ("Danger", c.danger),
                ("Warning", c.warning),
            ] {
                assert_eq!(*pair(&results, role, ground), Contrast::text(role, fg, ground, bg));
            }
            assert_eq!(
                *pair(&results, "Focus", ground),
                Contrast::edge("Focus", c.focus, ground, bg)
            );
            assert_eq!(
                *pair(&results, "Control boundary", ground),
                Contrast::edge("Control boundary", c.line, ground, bg)
            );
            assert_eq!(
                *pair(&results, "Filled control", ground),
                Contrast::edge("Filled control", c.accent, ground, bg)
            );
            let fill = mix(bg, c.focus, 36.0 / 255.0);
            assert_eq!(
                *pair(&results, "Text", selected),
                Contrast::text("Text", c.text, selected, fill)
            );
            assert_eq!(
                *pair(&results, "Muted", selected),
                Contrast::text("Muted", c.muted, selected, fill)
            );
            assert_eq!(
                *pair(&results, "Outline", selected),
                Contrast::edge("Outline", c.focus, selected, fill)
            );
            assert!(pair(&results, "Text", ground).passes(), "{name} on {ground}");
            assert!(pair(&results, "Focus", ground).passes(), "{name} on {ground}");
        }
        for (ground, bg) in [("canvas", c.canvas), ("surface", c.surface)] {
            for (role, color) in [
                ("Keyword", c.focus),
                ("String", c.success),
                ("Comment", c.muted),
                ("Number", c.warning),
                ("Punctuation", c.muted),
                ("Code", c.text),
            ] {
                assert_eq!(*pair(&results, role, ground), Contrast::text(role, color, ground, bg));
            }
        }
        assert!(pair(&results, "Filled label", "accent").passes(), "{name}");
        assert_eq!(
            *pair(&results, "Filled focus", "accent"),
            Contrast::edge("Filled focus", c.on_accent, "accent", c.accent)
        );
        assert_eq!(
            *pair(&results, "Terminal selection", "canvas"),
            Contrast::edge("Terminal selection", c.line, "canvas", c.canvas)
        );
        assert_eq!(
            *pair(&results, "Meter", "track"),
            Contrast::edge("Meter", c.focus, "track", c.line)
        );
        assert!(pair(&results, "Selected text", "terminal selection").passes(), "{name}");
    }
}

#[test]
fn all_sixteen_slots_and_the_selection_follow_the_terminal_config_in_order() {
    for theme in builtin_themes() {
        for studio in [false, true] {
            let active = ActiveTheme::from_theme(theme.clone(), studio, None);
            let ini = render_foot_ini(&active);
            let results = checks(&active.colors);
            let terminal = results
                .iter()
                .filter(|p| p.ground == "terminal")
                .copied()
                .collect::<Vec<_>>();
            assert_eq!(terminal, ansi(&active.colors));
            for (i, sample) in terminal.iter().enumerate() {
                let code = if i < 8 { "regular" } else { "bright" };
                assert!(sample.role.starts_with(&format!("ANSI {i:02} ")));
                assert!(ini.contains(&format!("{code}{}={:06x}\n", i % 8, sample.foreground)));
                assert_eq!(sample.background, active.colors.canvas);
            }
            let selected = pair(&results, "Selected text", "terminal selection");
            assert!(ini.contains(&format!("selection-background={:06x}\n", selected.background)));
            assert!(ini.contains(&format!("selection-foreground={:06x}\n", selected.foreground)));
        }
    }
}

#[test]
fn failures_stay_visible_without_rewriting_source_colors_or_rounding_up() {
    let mut c = builtin::nullkeel_light().colors;
    c.muted = c.surface_elevated;
    c.line = c.canvas;
    c.focus = c.canvas;
    c.on_accent = c.accent;
    c.warning = c.surface;
    c.danger = c.surface;
    c.success = c.surface;
    c.ansi.fill(c.canvas);
    let results = checks(&c);
    for (role, ground) in [
        ("Muted", "elevated"),
        ("Control boundary", "canvas"),
        ("Focus", "canvas"),
        ("Outline", "canvas selection"),
        ("Filled label", "accent"),
        ("Filled focus", "accent"),
        ("Terminal selection", "canvas"),
        ("Warning", "surface"),
        ("Danger", "surface"),
        ("Success", "surface"),
        ("Keyword", "canvas"),
        ("Number", "surface"),
        ("String", "surface"),
    ] {
        let failure = pair(&results, role, ground);
        assert!(!failure.passes(), "{failure:?}");
        assert_eq!(failure.foreground, failure.background);
    }
    assert_eq!(
        results.iter().filter(|p| p.ground == "terminal" && !p.passes()).count(),
        16
    );
    let below = Contrast::text("Text", 0x737874, "white", LIGHT_CONTENT);
    assert!(below.ratio() < 4.5 && below.ratio() > 4.495);
    assert!(!below.passes());
    assert!(Contrast::edge("Focus", 0x737874, "white", LIGHT_CONTENT).passes());
    let borderline = Contrast::text("Text", 0x5f7a8f, "white", LIGHT_CONTENT);
    assert!(!borderline.passes());
    assert!(borderline.to_string().contains("4.499:1"));
}

#[test]
fn each_overlay_is_measured_after_compositing_and_falls_back_independently() {
    for Variant { colors: c, .. } in variants() {
        let checks = checks(&c);
        let [full, motion, effects, blur, contrast] = overlays(&c);
        for sample in [full, motion, effects, blur, contrast] {
            assert!(checks.contains(&sample.on_light) && checks.contains(&sample.on_dark));
            assert_eq!(sample.opaque, sample.on_light.background == sample.on_dark.background);
        }
        assert!(!full.instant && !full.opaque);
        assert!(motion.instant && !motion.opaque);
        assert_eq!(motion.on_light.background, mix(LIGHT_CONTENT, c.surface_elevated, 0.9));
        assert_eq!(motion.on_dark.background, mix(DARK_CONTENT, c.surface_elevated, 0.9));
        assert!(effects.instant && effects.opaque);
        assert_eq!(effects.on_light.background, c.surface_elevated);
        assert!(!blur.instant && blur.opaque);
        assert_eq!(blur.on_dark.background, mix(c.surface, c.surface_elevated, 0.5));
        assert!(contrast.instant && contrast.opaque);
        assert!(contrast.on_light.ratio() >= 21.0);
        let combined = Conditions {
            reduced_motion: true,
            reduced_effects: true,
            missing_blur: true,
            high_contrast: true,
        };
        assert_eq!(combined.sample("High contrast", &c), contrast);
    }
}

#[test]
fn embedded_themes_and_studio_meet_every_review_target() {
    assert_eq!(builtin::nullkeel_black().colors.canvas, 0);
    let mut palettes = Vec::new();
    for (id, tone) in [
        ("nullkeel-dark", Appearance::Dark),
        ("nullkeel-light", Appearance::Light),
        ("nullkeel-black", Appearance::Dark),
        ("nullkeel-paper", Appearance::WarmPaper),
        ("nullkeel-mono", Appearance::Dark),
        ("warm-paper", Appearance::WarmPaper),
        ("catppuccin-mocha", Appearance::Dark),
        ("tokyo-night", Appearance::Dark),
        ("nord", Appearance::Dark),
        ("gruvbox-dark", Appearance::Dark),
    ] {
        let theme = crate::builtin_theme(id).unwrap_or_else(|| panic!("Missing {id}"));
        assert_eq!(theme.appearance, tone);
        assert!(variants().any(|sample| sample.name == theme.name
            && sample.colors == theme.colors
            && sample.appearance == tone
            && !sample.studio));
        assert!(!palettes.contains(&theme.colors));
        palettes.push(theme.colors);
    }
    assert_eq!(palettes.len(), BUILTIN_THEME_IDS.len());
    assert!(!palettes.contains(&ThemeColors::studio_neutral()));
    for Variant { name, colors: c, .. } in variants() {
        let results = checks(&c);
        assert_eq!(results.len(), 76, "{name}");
        let gaps: Vec<_> = results.into_iter().filter(|pair| !pair.passes()).collect();
        assert!(gaps.is_empty(), "{name}: {gaps:?}");
    }
}

#[test]
fn studio_keeps_status_and_terminal_hues_while_mono_is_fully_neutral() {
    let c = ThemeColors::studio_neutral();
    for value in [
        c.canvas,
        c.surface,
        c.surface_elevated,
        c.text,
        c.muted,
        c.line,
        c.accent,
        c.focus,
        c.on_accent,
    ] {
        let (r, g, b) = crate::rgb_components(value);
        assert!(r == g && g == b);
    }
    for red in [c.danger, c.ansi[1], c.ansi[9]] {
        let (r, g, b) = crate::rgb_components(red);
        assert!(r > g && r > b, "{red:06x}");
    }
    for green in [c.success, c.ansi[2], c.ansi[10]] {
        let (r, g, b) = crate::rgb_components(green);
        assert!(g > r && g > b, "{green:06x}");
    }
    let (r, g, b) = crate::rgb_components(c.warning);
    assert!(r > g && g > b);
    for pair in checks(&crate::builtin_theme("nullkeel-mono").unwrap().colors) {
        for value in [pair.foreground, pair.background] {
            let (r, g, b) = crate::rgb_components(value);
            assert!(r == g && g == b, "{pair:?}");
        }
    }
}

#[test]
fn foot_keeps_its_own_font_at_the_default_text_size_and_scales_it_to_the_half_point_elsewhere() {
    use crate::generators::{FOOT_FONT, FOOT_POINTS};
    use crate::typography::TextSize;

    let shipped = format!("font={FOOT_FONT}:size={FOOT_POINTS}");
    assert!(
        include_str!("../../../../base/desktop/foot.ini")
            .lines()
            .any(|line| line == shipped)
    );
    let mut previous = 0.;
    for size in TextSize::STOPS {
        let mut active = ActiveTheme::fallback();
        active.text_size = size;
        let ini = render_foot_ini(&active);
        let main = ini.split_once("[colors-dark]").unwrap().0;
        let fonts = main
            .lines()
            .filter(|line| line.starts_with("font="))
            .collect::<Vec<_>>();
        assert!(!ini.split_once("[colors-dark]").unwrap().1.contains("font="));
        let points = if size.is_default() {
            assert!(fonts.is_empty(), "{fonts:?}");
            FOOT_POINTS
        } else {
            let [font] = fonts[..] else { panic!("{fonts:?}") };
            let points = font.strip_prefix(&format!("font={FOOT_FONT}:size=")).unwrap();
            points.parse::<f32>().unwrap()
        };
        assert_eq!((points * 2.).fract(), 0., "{size}");
        assert!(points > previous, "{size}");
        let exact = FOOT_POINTS * f32::from(size.px()) / 13.;
        assert!((points - exact).abs() <= 0.25, "{size}");
        previous = points;
    }
}

#[test]
fn first_boot_foot_colors_match_the_generated_default() {
    let dark = ActiveTheme::fallback();
    let foot = include_str!("../../../../base/desktop/foot.ini");
    for row in render_foot_ini(&dark)
        .split_once("[colors-dark]\n")
        .unwrap()
        .1
        .lines()
        .take_while(|line| !line.is_empty())
    {
        assert!(foot.lines().any(|line| line == row), "{row}");
    }
}

#[test]
fn every_authored_color_has_a_repeatable_example_in_the_desktop_scenes() {
    use crate::{
        color::Rgb,
        editing::{Role, differences},
    };

    let a = builtin::nullkeel_dark().colors;
    assert_eq!(differences(&a, &a).count(), 0);
    for &role in Role::ALL {
        let value = role.rgb(&a) ^ 0xffffff;
        let mut plan = crate::editing::ColorPlan::default();
        plan.set(Appearance::Dark, role, Rgb::from_color(value)).unwrap();
        let b = plan.palette(
            Appearance::Dark,
            crate::extract::Study::Natural,
            Rgb::from_color(a.accent),
            Some((Appearance::Dark, &a)),
        );
        let change = differences(&a, &b).find(|d| d.role == role).unwrap();
        assert_eq!((change.a, change.b), (role.rgb(&a), value));
        let scene = &SCENES[change.scene];
        assert!(
            scene.marks_title(role) || scene.rows.iter().any(|row| row.marks(role)),
            "{role:?}"
        );
        let expected = match role {
            Role::Canvas | Role::Muted | Role::Focus | Role::Selection => "Files",
            Role::Elevated | Role::Success | Role::Danger => "Notifications",
            Role::Surface
            | Role::Text
            | Role::Warning
            | Role::Keyword
            | Role::String
            | Role::Number
            | Role::Comment
            | Role::Punctuation => "Editor",
            Role::OnAccent | Role::Accent | Role::Hover | Role::Pressed => "Studio Settings",
            _ => "Terminal",
        };
        assert_eq!(scene.title, expected, "{role:?}");
    }
}

#[test]
fn changes_include_linked_uses_and_distinguish_tokens_and_button_states() {
    use crate::{
        color::Rgb,
        editing::{Role, differences},
    };

    let a = builtin::nullkeel_dark().colors;
    let mut b = a.clone();
    b.focus ^= 0xffffff;
    b.details.selection = Some(Rgb::from_color(a.selection_tint()));
    b.ansi[11] ^= 0xffffff;
    let changed: Vec<_> = differences(&a, &b).map(|d| d.role).collect();
    assert_eq!(changed, [Role::Focus, Role::Keyword, Role::Ansi11]);
    let keyword = Sample::Code(&[(Syntax::Keyword, "let")]);
    assert!(keyword.marks(Role::Keyword));
    assert!(!keyword.marks(Role::String));
    assert!(Sample::Primary("Save").marks(Role::Pressed));
    assert!(!Sample::Hover("File").marks(Role::Hover));
    assert!(!Sample::Selected("File").marks(Role::Focus));
    assert!(Sample::Focused("File").marks(Role::Focus));
    assert!(Sample::Selected("File").marks(Role::Selection));
}
