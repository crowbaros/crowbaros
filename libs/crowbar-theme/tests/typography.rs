// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, ThemeStore,
    fontconfig::{family_args, read_faces},
    gtk_font, render_foot_ini,
    store::{AppSupport, Application, FileStatus},
    test_fonts,
    typography::{FontEdits, FontName, TextSize, Typography},
};
use proptest::prelude::*;
use std::{fs, os::unix::fs::symlink, path::Path};

const FONTCONFIG: &str = "fontconfig/conf.d/60-crowbaros-fonts.conf";

fn name(text: &str) -> FontName {
    FontName::new(text).unwrap()
}

fn fonts(interface: &str, monospace: &str) -> Typography {
    Typography {
        interface: name(interface),
        monospace: name(monospace),
    }
}

struct Account(tempfile::TempDir);

impl Account {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn store(&self) -> ThemeStore {
        ThemeStore::new(self.0.path().join("crowbaros"), self.0.path().join("system"))
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.path().join(file)).unwrap()
    }

    fn choose(&self, fonts: Typography) -> crowbar_theme::store::AppFiles {
        let mut lock = self.store().lock_appearance().unwrap();
        lock.save_preferences(|saved| saved.typography = fonts).unwrap();
        lock.project_app_files()
    }
}

#[test]
fn an_edit_sets_the_font_it_names_and_leaves_the_other() {
    let mut chosen = Typography::default();
    assert_eq!(
        (chosen.interface.as_str(), chosen.monospace.as_str()),
        ("Manrope", "IBM Plex Mono")
    );
    for (edit, expected) in [
        (
            FontEdits {
                interface: Some(name("Inter")),
                monospace: None,
            },
            fonts("Inter", "IBM Plex Mono"),
        ),
        (
            FontEdits {
                interface: None,
                monospace: Some(name("Maple Mono NF")),
            },
            fonts("Inter", "Maple Mono NF"),
        ),
        (FontEdits::default(), fonts("Inter", "Maple Mono NF")),
    ] {
        edit.apply(&mut chosen);
        assert_eq!(chosen, expected);
        assert_eq!(edit.is_empty(), edit == FontEdits::default());
    }
}

#[test]
fn real_font_names_are_taken_and_nothing_that_could_end_a_line_or_a_value_is() {
    let long = "x".repeat(FontName::MAX_BYTES + 1);
    for text in [
        "Inter",
        "Source Sans 3",
        "iA Writer Mono S",
        "Noto Sans CJK JP",
        "JetBrainsMono Nerd Font",
        "Rounded Mplus 1c",
        "Émigré Grotesk",
        "思源黑体",
        "M+ 1p",
        "Ubuntu (Condensed)",
        "Fira Code-Retina",
    ] {
        assert_eq!(name(text).as_str(), text);
        assert_eq!(serde_json::to_value(name(text)).unwrap(), text);
    }
    for text in [
        "",
        " Inter",
        "Inter ",
        "Two  Spaces",
        "a\nb",
        "a\tb",
        "a\"b",
        "a'b",
        "a:size=9",
        "a,b",
        "a<b>",
        "a&b",
        "a\\b",
        "a=b",
        "a;b",
        "a#b",
        "$(id)",
        "`id`",
        "-a",
        ".a",
        &long,
        "a\u{202e}b",
        "a\u{0}b",
    ] {
        assert!(FontName::new(text).is_err(), "{text:?}");
        assert!(serde_json::from_value::<FontName>(text.into()).is_err(), "{text:?}");
    }
}

proptest! {
    #[test]
    fn whatever_a_font_is_called_every_file_that_names_it_keeps_its_shape(text in "\\PC{1,70}|[A-Za-z0-9 ._()+-]{1,63}") {
        let Ok(font) = FontName::new(&text) else { return Ok(()) };
        prop_assert_eq!(font.as_str(), text.as_str());
        let mut active = ActiveTheme::fallback();
        let plain = render_foot_ini(&active).lines().count();
        active.typography = Typography { interface: font, monospace: font };
        let foot = render_foot_ini(&active);
        prop_assert_eq!(foot.lines().count(), plain + usize::from(!font.is_bundled() || font == FontName::INTERFACE));
        let gtk = gtk_font(font);
        prop_assert!(gtk.starts_with(&text) && gtk.ends_with(" 11") && !gtk.contains('\''));
        prop_assert_eq!(family_args(font)[2].matches(':').count(), 1);
        let account = Account::new();
        let files = account.choose(active.typography);
        prop_assert_eq!(files.fontconfig, FileStatus::Written);
        let rules = account.read(FONTCONFIG);
        prop_assert_eq!(rules.matches(&format!("<prefer><family>{text}</family></prefer>")).count(), 3);
        prop_assert_eq!(rules.matches('<').count(), rules.matches('>').count());
        let ghostty = account.read("crowbaros/ghostty.conf");
        let lines = ghostty.lines().filter(|line| line.starts_with("font-family")).collect::<Vec<_>>();
        prop_assert_eq!(lines, vec!["font-family = \"\"".to_owned(), format!("font-family = \"{text}\"")]);
    }
}

#[test]
fn a_comma_keeps_every_font_name_apart_from_its_size() {
    for font in [
        "Inter",
        "Source Sans 3",
        "Cormorant Unicase",
        "Alegreya SC West",
        "Rubik ExtraBlack",
    ] {
        assert_eq!(gtk_font(name(font)), format!("{font}, 11"));
    }
}

#[test]
fn the_chosen_fonts_reach_other_programs_and_follow_the_next_choice() {
    let account = Account::new();
    let files = account.choose(fonts("Inter", "Fira Code-X"));
    assert_eq!(
        [files.foot, files.ghostty, files.fontconfig],
        [FileStatus::Written, FileStatus::NotConfigured, FileStatus::Written]
    );
    assert!(
        account
            .read("foot/theme.ini")
            .contains("font=Fira Code\\-X:size=10.5\n")
    );
    assert!(
        account
            .read("crowbaros/ghostty.conf")
            .ends_with("font-family = \"\"\nfont-family = \"Fira Code-X\"\n")
    );
    let rules = account.read(FONTCONFIG);
    for (generic, font) in [
        ("sans-serif", "Inter"),
        ("system-ui", "Inter"),
        ("monospace", "Fira Code-X"),
    ] {
        assert!(rules.contains(&format!(
            "<family>{generic}</family>\n    <prefer><family>{font}</family></prefer>"
        )));
    }
    let again = account.choose(Typography::default());
    assert_eq!(again.fontconfig, FileStatus::Written);
    let rules = account.read(FONTCONFIG);
    assert!(rules.contains("Manrope") && rules.contains("IBM Plex Mono") && !rules.contains("Inter"));
    assert!(!account.read("foot/theme.ini").contains("font="));
    assert_eq!(account.choose(Typography::default()).fontconfig, FileStatus::Unchanged);
}

#[test]
fn a_font_the_person_set_themselves_stays_theirs() {
    let account = Account::new();
    let include = format!("include={}", account.0.path().join("foot/theme.ini").display());
    account.write("foot/foot.ini", &format!("{include}\nfont=Comic Mono:size=12\n"));
    account.write(
        "ghostty/config",
        "config-file = ../crowbaros/ghostty.conf\nfont-family = \"Comic Mono\"\n",
    );
    account.write(
        "fontconfig/fonts.conf",
        "<fontconfig><alias><family>monospace</family></alias></fontconfig>",
    );
    let own = ["foot/foot.ini", "ghostty/config", "fontconfig/fonts.conf"].map(|file| account.read(file));
    account.choose(fonts("Inter", "Fira Code"));
    assert!(!account.read("foot/theme.ini").contains("font="));
    assert!(account.read("foot/theme.ini").contains("background="));
    assert!(!account.read("crowbaros/ghostty.conf").contains("font-family"));
    let rules = account.read(FONTCONFIG);
    assert!(rules.contains("Inter") && !rules.contains("monospace") && !rules.contains("Fira Code"));
    let kept = ["foot/foot.ini", "ghostty/config", "fontconfig/fonts.conf"].map(|file| account.read(file));
    assert_eq!(kept, own);
}

#[test]
fn a_terminal_font_named_in_an_included_file_stays_the_persons() {
    let chosen = fonts("Inter", "Fira Code");
    let ours = "config-file = ../crowbaros/ghostty.conf\n";
    for own in [
        format!("{ours}config-file = mine.conf\n"),
        format!("config-file = mine.conf\n{ours}"),
        format!("{ours}config-file = ?\"deeper/first.conf\"\n"),
        format!("{ours}config-file = linked.conf\n"),
        format!("{ours}config-file = ~/elsewhere/mine.conf\n"),
        format!("{ours}config-file = folder\n"),
    ] {
        let account = Account::new();
        account.write("ghostty/config", &own);
        account.write("ghostty/mine.conf", "font-family = \"Liberation Mono\"\n");
        account.write("ghostty/deeper/first.conf", "config-file = second.conf\n");
        account.write(
            "ghostty/deeper/second.conf",
            "config-file = first.conf\nfont-family = Hack\n",
        );
        account.write("ghostty/folder/a.conf", "");
        symlink(
            account.0.path().join("ghostty/mine.conf"),
            account.0.path().join("ghostty/linked.conf"),
        )
        .unwrap();
        account.choose(chosen);
        let written = account.read("crowbaros/ghostty.conf");
        assert!(
            written.contains("background") && !written.contains("font-family"),
            "{own}"
        );
    }
    let account = Account::new();
    account.write(
        "ghostty/config",
        &format!("{ours}config-file = ?missing.conf\nconfig-file = keys.conf\n"),
    );
    account.write("ghostty/keys.conf", "font-size = 20\nkeybind = a=b\n");
    account.choose(chosen);
    assert!(
        account
            .read("crowbaros/ghostty.conf")
            .contains("font-family = \"Fira Code\"")
    );

    let account = Account::new();
    let at = |file: &str| account.0.path().join(file).display().to_string();
    let ours = format!("include={}\n", at("foot/theme.ini"));
    account.write("foot/foot.ini", &format!("{ours}include={}\n", at("foot/mine.ini")));
    account.write("foot/mine.ini", "font=Liberation Mono:size=12\n");
    account.choose(chosen);
    assert!(!account.read("foot/theme.ini").contains("font="));
    account.write("foot/mine.ini", "pad=4x4\n");
    account.choose(fonts("Inter", "Hack"));
    assert!(account.read("foot/theme.ini").contains("font=Hack:"));
}

#[test]
fn a_ghostty_text_size_scales_the_persons_own_and_waits_while_a_file_of_theirs_cannot_be_read() {
    for (included, size) in [("mine.conf", Some("font-size = 24.5")), ("folder", None)] {
        let account = Account::new();
        account.write(
            "ghostty/config",
            &format!("config-file = ../crowbaros/ghostty.conf\nconfig-file = {included}\n"),
        );
        account.write("ghostty/mine.conf", "font-size = 20\n");
        account.write("ghostty/folder/mine.conf", "font-size = 20\n");
        let mut lock = account.store().lock_appearance().unwrap();
        lock.save_preferences(|saved| saved.text_size = TextSize::new(16).unwrap())
            .unwrap();
        lock.project_app_files();
        let written = account.read("crowbaros/ghostty.conf");
        assert!(written.contains("background"));
        assert_eq!(
            written.lines().find(|line| line.contains("font-size")),
            size,
            "{included}"
        );
    }
}

#[test]
fn a_linked_fontconfig_file_is_read_like_any_other_of_the_persons() {
    let rule = "<fontconfig><alias><family>monospace</family></alias></fontconfig>";
    for link in ["fontconfig/conf.d/90-mine.conf", "fontconfig/fonts.conf"] {
        let account = Account::new();
        account.write("dotfiles/mine.conf", rule);
        account.write("fontconfig/conf.d/README", "");
        symlink(account.0.path().join("dotfiles/mine.conf"), account.0.path().join(link)).unwrap();
        let files = account.choose(fonts("Inter", "Fira Code"));
        assert_eq!(files.fontconfig, FileStatus::Written, "{link}");
        let rules = account.read(FONTCONFIG);
        assert!(rules.contains("Inter") && !rules.contains("Fira Code"), "{link}");
    }
    let account = Account::new();
    account.write("fontconfig/conf.d/README", "");
    symlink("10-loop.conf", account.0.path().join("fontconfig/conf.d/10-loop.conf")).unwrap();
    assert_eq!(
        account.choose(fonts("Inter", "Fira Code")).fontconfig,
        FileStatus::Written
    );
    let rules = account.read(FONTCONFIG);
    assert!(!rules.contains("Inter") && !rules.contains("Fira Code"));

    let account = Account::new();
    account.write("dotfiles/conf.d/10-mine.conf", rule);
    symlink(account.0.path().join("dotfiles"), account.0.path().join("fontconfig")).unwrap();
    assert_eq!(
        account.choose(fonts("Inter", "Fira Code")).fontconfig,
        FileStatus::Personal
    );
    assert!(
        !account
            .0
            .path()
            .join("dotfiles/conf.d/60-crowbaros-fonts.conf")
            .exists()
    );
}

struct Fontconfig {
    account: Account,
    program: Option<&'static str>,
}

impl Fontconfig {
    fn new() -> Self {
        let account = Account::new();
        account.write(
            "fonts.conf",
            &format!(
                "<fontconfig><dir>{0}/fonts</dir><cachedir>{0}/cache</cachedir>\n\
                 <include ignore_missing=\"yes\" prefix=\"xdg\">fontconfig/conf.d</include>\n\
                 <include ignore_missing=\"yes\" prefix=\"xdg\">fontconfig/fonts.conf</include></fontconfig>",
                account.0.path().display()
            ),
        );
        for (name, even) in [("Manrope", false), ("IBM Plex Mono", true)] {
            let file = account.0.path().join(format!("fonts/{name}.ttf"));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, test_fonts::font(&[name], even)).unwrap();
        }
        let program = Some("/usr/bin/fc-match").filter(|program| Path::new(program).exists());
        Self { account, program }
    }

    fn store(&self) -> ThemeStore {
        let home = self.account.0.path().join("home");
        ThemeStore::new(home.join(".config/crowbaros"), self.account.0.path().join("system"))
    }

    fn write(&self, file: &str, text: &str) {
        self.account.write(&format!("home/{file}"), text);
    }

    fn choose(&self, fonts: Typography) {
        let mut lock = self.store().lock_appearance().unwrap();
        lock.save_preferences(|saved| saved.typography = fonts).unwrap();
        assert_eq!(lock.project_app_files().fontconfig, FileStatus::Written);
    }

    fn rules(&self) -> String {
        self.account.read(&format!("home/.config/{FONTCONFIG}"))
    }

    fn matched(&self, generic: &str) -> Option<String> {
        let home = self.account.0.path().join("home");
        let output = std::process::Command::new(self.program?)
            .args(["--format=%{family[0]}".to_owned(), generic.replace('-', "\\-")])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("FONTCONFIG_FILE", self.account.0.path().join("fonts.conf"))
            .output()
            .unwrap();
        Some(String::from_utf8(output.stdout).unwrap())
    }
}

#[test]
fn a_fontconfig_rule_of_the_persons_wins_wherever_an_include_leads_to_it() {
    let rule = |family: &str| {
        format!(
            "<fontconfig><alias binding=\"same\"><family>{family}</family>\
             <prefer><family>Manrope</family></prefer></alias></fontconfig>"
        )
    };
    let here = Fontconfig::new();
    here.choose(fonts("IBM Plex Mono", "IBM Plex Mono"));
    for generic in ["monospace", "sans-serif"] {
        let matched = here.matched(generic);
        assert!(
            matched.as_deref().is_none_or(|family| family == "IBM Plex Mono"),
            "{generic}: {matched:?}"
        );
    }
    let shapes = [
        "<include>HOME/dots/mine.conf</include>",
        "<include>~/dots/mine.conf</include>",
        "<include prefix=\"xdg\">../dots/mine.conf</include>",
        "<include prefix=\"xdg\">/../dots/mine.conf</include>",
        "<include ignore_missing=\"yes\"\n>~/dots/rules</include>",
        "<include>~/dots/first.conf</include>",
        "<include>~/dots/linked.conf</include>",
        "<include>~/dots/&#109;ine.conf</include>",
    ];
    for (shape, family) in shapes
        .into_iter()
        .zip(["monospace", " Mono space ", "MONOSPACE"].into_iter().cycle())
    {
        let here = Fontconfig::new();
        let home = here.account.0.path().join("home").display().to_string();
        here.write("dots/mine.conf", &rule(family));
        here.write("dots/rules/10-mine.conf", &rule(family));
        here.write(
            "dots/first.conf",
            "<fontconfig><include>~/dots/mine.conf</include><include>~/dots/first.conf</include></fontconfig>",
        );
        symlink("mine.conf", format!("{home}/dots/linked.conf")).unwrap();
        here.write(
            ".config/fontconfig/fonts.conf",
            &format!("<fontconfig>{}</fontconfig>", shape.replace("HOME", &home)),
        );
        let before = here.matched("monospace");
        assert!(before.as_deref().is_none_or(|family| family == "Manrope"), "{shape}");
        here.choose(fonts("IBM Plex Mono", "IBM Plex Mono"));
        assert_eq!(here.matched("monospace"), before, "{shape}");
        assert!(!here.rules().contains("monospace"), "{shape}");
    }
}

fn personal_rule() -> impl Strategy<Value = String> {
    let families = [
        "sans-serif",
        "system-ui",
        "monospace",
        " Mono space ",
        "sans",
        "mono",
        "Helvetica",
        "IBM Plex Mono",
    ];
    let family = prop::sample::select(families.to_vec());
    let drawn = prop::sample::select(vec!["Manrope", "IBM Plex Mono", "Nowhere"]);
    let binding = prop::sample::select(vec!["same", "strong", "weak"]);
    let list = prop::sample::select(vec!["prefer", "accept", "default"]);
    let modes = [
        "assign",
        "assign_replace",
        "prepend",
        "prepend_first",
        "append",
        "append_last",
    ];
    let mode = prop::sample::select(modes.to_vec());
    let test = (
        prop::sample::select(vec!["any", "all"]),
        prop::sample::select(vec!["family", "family", "lang"]),
        prop::sample::select(vec!["eq", "contains", "not_eq", "not_contains"]),
        family.clone(),
    )
        .prop_map(|(qual, name, compare, family)| {
            format!("<test qual='{qual}' compare = \"{compare}\" name=\"{name}\"><string>{family}</string></test>")
        });
    let tests = prop::collection::vec(test, 0..3);
    prop_oneof![
        1 => (binding.clone(), family, list, drawn.clone()).prop_map(|(binding, family, list, drawn)| format!(
            "<alias binding=\"{binding}\"><family>{family}</family><{list}><family>{drawn}</family></{list}></alias>"
        )),
        3 => (tests, mode, binding, drawn).prop_map(|(tests, mode, binding, drawn)| format!(
            "<match>{}<edit name=\"family\" mode=\"{mode}\" binding=\"{binding}\"><string>{drawn}</string></edit></match>",
            tests.concat()
        )),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_font_that_a_rule_of_the_persons_leads_to_is_never_changed_by_a_choice(
        rules in prop::collection::vec(personal_rule(), 1..3),
        late in any::<bool>(),
        swapped in any::<bool>(),
    ) {
        let here = Fontconfig::new();
        let generics = ["sans-serif", "system-ui", "monospace"];
        let matched = || generics.map(|generic| here.matched(generic));
        let without = matched();
        let file = if late { "conf.d/90-mine.conf" } else { "fonts.conf" };
        here.write(&format!(".config/fontconfig/{file}"), &format!("<fontconfig>{}</fontconfig>", rules.concat()));
        let theirs = matched();
        here.choose(if swapped { fonts("IBM Plex Mono", "Manrope") } else { fonts("Manrope", "IBM Plex Mono") });
        let chosen = matched();
        for (at, generic) in generics.into_iter().enumerate() {
            if theirs[at] != without[at] {
                prop_assert_eq!(&chosen[at], &theirs[at], "{} was {:?} without them", generic, &without[at]);
            }
        }
    }
}

#[test]
fn a_rule_for_every_family_is_the_persons_and_one_for_another_family_or_property_is_not() {
    let edit = "<edit name=\"family\" mode=\"prepend\"><string>IBM Plex Mono</string></edit>";
    let test = |compare: &str| format!("<test name=\"family\"{compare}><string>Helvetica</string></test>");
    for (rule, follows) in [
        (format!("<match>{edit}</match>"), false),
        (format!("<match target=\"pattern\">{edit}</match>"), false),
        (format!("<match>{}{edit}</match>", test(" compare='contains'")), false),
        (format!("<match>{}{edit}</match>", test(" compare='not_eq'")), false),
        (
            format!("<match><test name=\"family\"><const>x</const></test>{edit}</match>"),
            false,
        ),
        (
            format!("<match><test name=\"lang\"><string>ja</string></test>{edit}</match>"),
            false,
        ),
        (format!("<match>{}</match><match>{edit}</match>", test("")), false),
        (format!("<match>{}{edit}</match>", test("")), true),
        (
            format!("<match>{}{edit}</match>", test("\n compare = \"eq\" qual='any'")),
            true,
        ),
        (
            "<match><edit name=\"hintstyle\"><const>hintslight</const></edit></match>".into(),
            true,
        ),
        (
            "<match target=\"font\"><edit name=\"family\"><string>x</string></edit></match>".into(),
            true,
        ),
    ] {
        let account = Account::new();
        account.write("fontconfig/fonts.conf", &format!("<fontconfig>{rule}</fontconfig>"));
        account.choose(fonts("Inter", "Fira Code"));
        let rules = account.read(FONTCONFIG);
        assert_eq!(
            [rules.contains("Inter"), rules.contains("Fira Code")],
            [follows; 2],
            "{rule}"
        );
    }
}

#[test]
fn a_fontconfig_file_that_cannot_be_followed_counts_as_the_persons_and_one_that_is_not_there_does_not() {
    let fonts = fonts("Inter", "Fira Code");
    for (shape, follows) in [
        ("<include>~/dots/gone.conf</include>", true),
        ("<include>/etc/fonts/fonts.conf</include>", true),
        ("<include>/etc/fonts/conf.d</include>", true),
        (
            "<!-- <family>monospace</family> <include>~/dots/closed</include> -->",
            true,
        ),
        ("<include>~/dots/names.conf</include>", true),
        ("<include>~other/fonts.conf</include>", false),
        ("<!-- <family>monospace</family>", false),
        ("<![CDATA[x]]>", false),
        ("<match><edit name=\"&#102;amily\"/></match>", false),
        ("<include>~/dots/loop.conf</include>", false),
        ("<include>~/dots/chain-0.conf</include>", false),
    ] {
        let here = Fontconfig::new();
        here.write("dots/names.conf", "<fontconfig><dir>~/monospace</dir></fontconfig>");
        for at in 0..80 {
            let next = format!(
                "<fontconfig><include>~/dots/chain-{}.conf</include></fontconfig>",
                at + 1
            );
            here.write(&format!("dots/chain-{at}.conf"), &next);
        }
        symlink("loop.conf", here.account.0.path().join("home/dots/loop.conf")).unwrap();
        here.write(
            ".config/fontconfig/fonts.conf",
            &format!("<fontconfig>{shape}</fontconfig>"),
        );
        here.choose(fonts);
        let rules = here.rules();
        assert_eq!(
            [rules.contains("Inter"), rules.contains("Fira Code")],
            [follows; 2],
            "{shape}"
        );
    }
}

#[test]
fn the_two_fonts_a_new_account_gets_in_ghostty_give_way_to_a_choice() {
    let account = Account::new();
    account.write("ghostty/config", include_str!("../../../base/desktop/ghostty/config"));
    account.choose(fonts("Inter", "Fira Code"));
    assert!(
        account
            .read("crowbaros/ghostty.conf")
            .contains("font-family = \"Fira Code\"")
    );
    let store = account.store();
    let saved = store.display_appearance().unwrap();
    assert_eq!(
        AppSupport::inspect(&store, &saved, Application::Ghostty),
        AppSupport::Reload
    );
}

#[test]
fn a_fontconfig_file_somebody_edited_or_put_there_is_left_alone() {
    let account = Account::new();
    account.write(FONTCONFIG, "<fontconfig/>");
    assert_eq!(
        account.choose(fonts("Inter", "Fira Code")).fontconfig,
        FileStatus::Personal
    );
    assert_eq!(account.read(FONTCONFIG), "<fontconfig/>");
    let account = Account::new();
    account.choose(fonts("Inter", "Fira Code"));
    account.write(FONTCONFIG, "<fontconfig><!-- mine --></fontconfig>");
    assert_eq!(
        account.choose(fonts("Geist", "Fira Code")).fontconfig,
        FileStatus::Personal
    );
    assert!(account.read(FONTCONFIG).contains("mine"));
}

#[test]
fn listed_fonts_are_read_with_their_kind_and_unusable_names_are_left_out() {
    let faces = read_faces(concat!(
        "Inter\t\t180\t0\tFalse\t/f/Inter-SemiBold.otf\n",
        "Iosevka Nerd Font\t90\t80\t100\tFalse\t/f/Iosevka Italic.ttf\n",
        "JetBrainsMono Nerd Font Propo\t100\t80\t0\tFalse\t/f/p.ttf\n",
        "Noto Sans Mono\t\t80\t0\tTrue\t/f/a\tb.ttf\n",
        "Maple Mono NF\t100\t[40 200]\t0\tTrue\t/f/m.ttf\n",
        "Bad\"Name\t100\t80\t0\tFalse\t/f/bad.ttf\n",
        "Relative\t100\t80\t0\tFalse\tbad.ttf\n",
        "short\t100\n",
    ));
    let read: Vec<_> = faces
        .iter()
        .map(|face| {
            (
                face.family.as_str(),
                face.monospace,
                face.symbols,
                face.italic,
                face.weight,
                face.variable,
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            ("Inter", false, false, false, 180., false),
            ("Iosevka Nerd Font", true, true, true, 80., false),
            ("JetBrainsMono Nerd Font Propo", false, true, false, 80., false),
            ("Noto Sans Mono", true, false, false, 80., true),
            ("Maple Mono NF", true, true, false, 80., true),
        ]
    );
    assert_eq!(faces[3].file, Path::new("/f/a\tb.ttf"));
}
