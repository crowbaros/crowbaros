// SPDX-License-Identifier: MIT

use std::{fs, path::Path, sync::Arc, sync::Mutex};

use sha2::{Digest, Sha256};

use super::{Check, Checker, Source, Unavailable, english, insert, load, prose::Prose, word_key};

const AFFIXES: &str = "\
SET UTF-8
ICONV 1
ICONV ’ '
NOSUGGEST !
PFX A Y 1
PFX A 0 re .
SFX G Y 2
SFX G e ing e
SFX G 0 ing [^e]
SFX S Y 4
SFX S y ies [^aeiou]y
SFX S 0 s [aeiou]y
SFX S 0 es [sxzh]
SFX S 0 s [^sxzhy]
SFX V N 1
SFX V e ive e
SFX M Y 1
SFX M 0 's .
";

const ENGLISH: &str = "\
20
the
installation
note/S
in
don't
write/AG
city/S
box/S
day/S
act/AG
create/AV
artist/M
spelling
spieling
receive
hidden/S!
separate
definitely
open
lever
";

const PROJECT: &str = "Lever\nCrowbarOS\nWayland\nGPUI\nrunit\n";

fn checker() -> Checker {
    Checker::shared(&Mutex::new(None), || {
        let mut words = english::expand(AFFIXES, ENGLISH)?;
        for name in PROJECT.lines() {
            insert(&mut words, name, Source::Project)?;
        }
        Ok(words)
    })
    .unwrap()
}

#[test]
fn recognizes_stems_applicable_affixes_and_only_permitted_combinations() {
    let checker = checker();
    for word in [
        "act",
        "acting",
        "react",
        "reacting",
        "writing",
        "rewrite",
        "rewriting",
        "creative",
        "recreate",
        "cities",
        "days",
        "boxes",
        "ARTIST’S",
        "artist's",
        "Don't",
        "DON’T",
        "GPUI",
        "crowbaros",
        "Wayland",
    ] {
        assert_eq!(checker.check(word), Check::Shipped, "{word}");
        assert!(checker.suggestions(word).is_empty());
    }
    for word in [
        "recreative",
        "writeing",
        "citys",
        "boxs",
        "dayies",
        "rewrote",
        "instalation",
    ] {
        assert_eq!(checker.check(word), Check::Misspelled, "{word}");
    }
}

#[test]
fn routine_checks_leave_only_the_draft_typo_for_the_menu() {
    let checker = checker();
    let text = "$review the instalation notes in README.md";
    let problems: Vec<_> = Prose::Drawer
        .words(text, &[])
        .into_iter()
        .map(|r| &text[r])
        .filter(|word| checker.check(word) == Check::Misspelled)
        .collect();
    assert_eq!(problems, ["instalation"]);
    for (typo, correction) in [
        ("instalation", "installation"),
        ("recieve", "receive"),
        ("teh", "the"),
        ("seperate", "separate"),
        ("speling", "spelling"),
        ("definately", "definitely"),
        ("CrobwarOS", "CrowbarOS"),
        ("Levr", "Lever"),
    ] {
        assert_eq!(checker.suggestions(typo)[0], correction, "{typo}");
    }
    assert_eq!(checker.check("hiddens"), Check::Shipped);
    assert!(checker.suggestions("hiddden").is_empty());
    assert!(checker.suggestions("hiddnes").is_empty());
}

#[test]
fn learned_words_keep_their_spelling_and_can_be_replaced_without_mutating_existing_checks() {
    let original = checker();
    let learned = original.with_personal(["Omarchy", "OMARCHY", "the", "GPUI", "Élan", "cafe\u{301}", "isn’t"]);
    assert_eq!(learned.check("omarchy"), Check::Learned);
    assert_eq!(learned.check("isn't"), Check::Learned);
    assert_eq!(learned.check("CAFE\u{301}"), Check::Learned);
    assert_eq!(learned.check("the"), Check::Shipped);
    assert_eq!(learned.check("gpui"), Check::Shipped);
    assert_eq!(learned.suggestions("Éln"), ["Élan"]);
    assert_eq!(learned.suggestions("Omachry"), ["Omarchy"]);
    let removed = learned.with_personal(["Élan"]);
    for snapshot in [original, removed] {
        assert_eq!(snapshot.check("Omarchy"), Check::Misspelled);
        assert!(snapshot.suggestions("Omachry").is_empty());
        assert!(Arc::ptr_eq(&snapshot.shipped, &learned.shipped));
    }
    assert_eq!(learned.suggestions("Omachry"), ["Omarchy"]);
}

#[test]
fn ranking_is_stable_distinct_and_limited_across_vocabularies() {
    let checker = checker().with_personal(["Bat", "bat", "BAT", "hat", "mat", "cat", "fat", "vat", "rat"]);
    for _ in 0..10 {
        assert_eq!(checker.suggestions("sat"), ["Bat", "cat", "fat", "hat", "mat"]);
    }
    assert!(checker.suggestions("zyxwvutsrqponm").is_empty());
}

#[test]
fn invalid_or_extreme_input_is_ignored_before_lookup_and_ranking() {
    let checker = checker();
    for text in [
        "",
        " ",
        "a b",
        "a\nb",
        "’",
        "'start",
        "end’",
        "a''b",
        "a’'b",
        "a’\u{301}b",
        "\u{301}no",
        "3rd",
        "a-b",
        "a\0b",
        "x/y",
        "foo_bar",
        "word.",
        "🦀",
        "ℹ️",
        "word\u{fe0f}",
        &"é".repeat(500_000),
    ] {
        assert!(word_key(text).is_none());
        assert_eq!(checker.check(text), Check::Skip);
        assert!(checker.suggestions(text).is_empty());
        assert!(checker.with_personal([text]).personal.is_empty());
    }
    assert_eq!(checker.check(&"é".repeat(64)), Check::Misspelled);
}

fn stage(dir: &Path) -> String {
    let mut pins = String::new();
    for (name, contents) in [
        ("en_US.aff", AFFIXES),
        ("en_US.dic", ENGLISH),
        ("crowbaros.txt", PROJECT),
    ] {
        fs::write(dir.join(name), contents).unwrap();
        let digest = Sha256::digest(contents);
        use std::fmt::Write;
        writeln!(pins, "{digest:x}  {name}").unwrap();
    }
    pins
}

#[test]
fn missing_unreadable_mismatched_and_oversize_files_fail_quietly_then_retry() {
    for name in ["en_US.aff", "en_US.dic", "crowbaros.txt"] {
        let dir = tempfile::tempdir().unwrap();
        let pins = stage(dir.path());
        let cache = Mutex::new(None);
        let get = || Checker::shared(&cache, || load::verified(dir.path(), &pins));
        let path = dir.path().join(name);
        fs::remove_file(&path).unwrap();
        assert!(matches!(get(), Err(Unavailable)));
        fs::create_dir(&path).unwrap();
        assert!(matches!(get(), Err(Unavailable)));
        fs::remove_dir(&path).unwrap();
        fs::write(&path, "1\nword\n").unwrap();
        assert!(matches!(get(), Err(Unavailable)));
        fs::write(&path, vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(matches!(get(), Err(Unavailable)));
        stage(dir.path());
        let ready = get().unwrap();
        assert_eq!(ready.check("installation"), Check::Shipped);
        assert_eq!(ready.check("gpui"), Check::Shipped);
        let again = Checker::shared(&cache, || unreachable!()).unwrap();
        assert!(Arc::ptr_eq(&ready.shipped, &again.shipped));
    }
}

#[test]
fn malformed_files_cannot_create_an_empty_or_partial_dictionary() {
    for affixes in [
        "",
        "SET ASCII",
        "SET UTF-8\nSFX X Y 1",
        "SET UTF-8\nSFX X Y 1\nSFX W 0 s .",
        "SET UTF-8\nSFX A Y 1\nSFX A 0 s [abc",
        "SET UTF-8\nUNKNOWN FLAG",
    ] {
        assert!(english::expand(affixes, "1\nword").is_err());
    }
    for words in [
        "",
        "0",
        "count\nword",
        "2\nword",
        "1\ncat\ndog",
        "1\n0/n",
        "1\nfoo/Q",
        "1\nbad word",
        "999999999999999999999999999\nword",
    ] {
        assert!(english::expand(AFFIXES, words).is_err());
    }
}

#[test]
fn simultaneous_fields_share_one_successful_load() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let reads = AtomicUsize::new(0);
    let cache = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let checker = Checker::shared(&cache, || {
                    reads.fetch_add(1, Ordering::SeqCst);
                    english::expand(AFFIXES, ENGLISH)
                })
                .unwrap();
                assert_eq!(checker.check("writing"), Check::Shipped);
            });
        }
    });
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[test]
fn ordinary_replacements_follow_the_typed_case_and_names_keep_their_preferred_form() {
    let checker = checker().with_personal(["Omarchy"]);
    for (typo, expected) in [
        ("levr", "lever"),
        ("Levr", "Lever"),
        ("teh", "the"),
        ("Teh", "The"),
        ("TEH", "THE"),
        ("Don’tt", "Don’t"),
        ("don’tt", "don’t"),
        ("crobwaros", "CrowbarOS"),
        ("OMACHRY", "Omarchy"),
        ("gupi", "GPUI"),
        ("waylnd", "Wayland"),
        ("RNUIT", "runit"),
    ] {
        assert_eq!(checker.suggestions(typo)[0], expected, "{typo}");
    }
}

#[test]
fn a_proper_noun_never_overrides_an_ordinary_inflection_in_either_order() {
    for text in ["2\nReading\nread/G", "2\nread/G\nReading"] {
        let checker = Checker::shared(&Mutex::new(None), || english::expand(AFFIXES, text)).unwrap();
        assert_eq!(checker.suggestions("raeding")[0], "reading");
        assert_eq!(checker.suggestions("Raeding")[0], "Reading");
    }
}

#[test]
fn invalid_empty_suffix_classes_fail_instead_of_becoming_wildcards() {
    for class in ["[]", "[^]"] {
        let rules = format!("SET UTF-8\nSFX S Y 1\nSFX S 0 s {class}");
        assert!(english::expand(&rules, "1\nfield/S").is_err());
    }
}

#[test]
fn an_interrupted_load_leaves_no_snapshot_and_can_retry() {
    let cache = Mutex::new(None);
    let interrupted = std::panic::catch_unwind(|| Checker::shared(&cache, || panic!("load interrupted")));
    assert!(interrupted.is_err());
    let checker = Checker::shared(&cache, || english::expand(AFFIXES, ENGLISH)).unwrap();
    assert_eq!(checker.check("installation"), Check::Shipped);
}

#[test]
fn ordinary_words_with_non_ascii_letters_follow_capitalization() {
    let checker = Checker::shared(&Mutex::new(None), || english::expand("SET UTF-8", "2\néclair\ncafé")).unwrap();
    assert_eq!(checker.suggestions("Écliar")[0], "Éclair");
    assert_eq!(checker.suggestions("CAFE")[0], "CAFÉ");
}

#[test]
#[ignore = "requires the verified files staged for a Base dictionary refresh"]
fn pinned_english() {
    let checker = Checker::shared(&Mutex::new(None), || match std::env::var_os("SPELLING_DATA_DIR") {
        Some(dir) => load::verified(Path::new(&dir), load::PINS),
        None => load::installed(),
    })
    .expect("stage the verified files in SPELLING_DATA_DIR or install Base's spelling data");
    let text = "$review the instalation notes in README.md";
    let flagged = Prose::Drawer
        .words(text, &[])
        .into_iter()
        .map(|range| &text[range])
        .filter(|word| checker.check(word) == Check::Misspelled)
        .collect::<Vec<_>>();
    assert_eq!(flagged, ["instalation"]);
    for word in [
        "notes",
        "writing",
        "organizing",
        "don't",
        "don’t",
        "CrowbarOS",
        "GPUI",
        "runit",
        "Wayland",
    ] {
        assert_eq!(checker.check(word), Check::Shipped, "{word}");
    }
    for (typo, expected) in [
        ("instalation", "installation"),
        ("teh", "the"),
        ("recieve", "receive"),
        ("seperate", "separate"),
        ("speling", "spelling"),
        ("definately", "definitely"),
        ("raeding", "reading"),
        ("feilds", "fields"),
        ("levr", "lever"),
        ("Levr", "Lever"),
        ("RNUIT", "runit"),
        ("CrobwarOS", "CrowbarOS"),
    ] {
        assert_eq!(
            checker.suggestions(typo).first().map(String::as_str),
            Some(expected),
            "{typo}"
        );
    }
    let learned = checker.with_personal(["Omarchy"]);
    assert_eq!(learned.suggestions("Omachry")[0], "Omarchy");
    assert!(
        !learned
            .with_personal([])
            .suggestions("Omachry")
            .iter()
            .any(|s| s == "Omarchy")
    );
}
