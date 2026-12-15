// SPDX-License-Identifier: MIT

use std::collections::HashMap;

use super::{Source, Unavailable, Words, insert};

struct Suffix<'a> {
    strip: &'a str,
    add: &'a str,
    ending: &'a str,
    class: &'a str,
    negate: bool,
}

impl<'a> Suffix<'a> {
    fn parse(strip: &'a str, add: &'a str, condition: &'a str) -> Result<Self, Unavailable> {
        let (class, ending) = if let Some(pattern) = condition.strip_prefix('[') {
            pattern.split_once(']').ok_or(Unavailable)?
        } else {
            ("", if condition == "." { "" } else { condition })
        };
        let negate = class.starts_with('^');
        let class = class.strip_prefix('^').unwrap_or(class);
        if (condition.starts_with('[') && class.is_empty())
            || !class.bytes().chain(ending.bytes()).all(|ch| ch.is_ascii_alphabetic())
        {
            return Err(Unavailable);
        }
        Ok(Self {
            strip: if strip == "0" { "" } else { strip },
            add,
            ending,
            class,
            negate,
        })
    }

    fn apply(&self, stem: &str) -> Option<String> {
        let rest = stem.strip_suffix(self.ending)?;
        if !self.class.is_empty() && self.class.contains(rest.chars().next_back()?) == self.negate {
            return None;
        }
        let base = stem.strip_suffix(self.strip)?;
        Some(format!("{base}{}", self.add))
    }
}

#[derive(Default)]
struct Rules<'a> {
    prefixes: HashMap<u8, &'a str>,
    suffixes: HashMap<u8, (bool, Vec<Suffix<'a>>)>,
}

impl<'a> Rules<'a> {
    fn parse(affixes: &'a str) -> Result<Self, Unavailable> {
        let mut rules = Self::default();
        let mut lines = affixes
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'));
        if lines.next() != Some("SET UTF-8") {
            return Err(Unavailable);
        }
        while let Some(header) = lines.next() {
            let fields = header.split_ascii_whitespace().collect::<Vec<_>>();
            let &[kind @ ("PFX" | "SFX"), flag, cross @ ("Y" | "N"), count] = fields.as_slice() else {
                match fields.as_slice() {
                    ["TRY" | "WORDCHARS" | "COMPOUNDMIN" | "COMPOUNDRULE" | "REP", _]
                    | ["ICONV", "1"]
                    | ["ICONV", "’", "'"]
                    | ["NOSUGGEST", "!"]
                    | ["ONLYINCOMPOUND", "c"]
                    | ["REP", _, _] => continue,
                    _ => return Err(Unavailable),
                }
            };
            let &[id] = flag.as_bytes() else {
                return Err(Unavailable);
            };
            let count = count.parse::<usize>().map_err(|_| Unavailable)?;
            if count == 0 || rules.prefixes.contains_key(&id) || rules.suffixes.contains_key(&id) {
                return Err(Unavailable);
            }
            for _ in 0..count {
                let row = lines
                    .next()
                    .ok_or(Unavailable)?
                    .split_ascii_whitespace()
                    .collect::<Vec<_>>();
                let &[name, group, strip, add, test] = row.as_slice() else {
                    return Err(Unavailable);
                };
                if name != kind || group != flag {
                    return Err(Unavailable);
                }
                if kind == "PFX" {
                    if (count, cross, strip, test) != (1, "Y", "0", ".") {
                        return Err(Unavailable);
                    }
                    rules.prefixes.insert(id, add);
                } else {
                    let suffix = Suffix::parse(strip, add, test)?;
                    rules
                        .suffixes
                        .entry(id)
                        .or_insert_with(|| (cross == "Y", Vec::new()))
                        .1
                        .push(suffix);
                }
            }
        }
        Ok(rules)
    }

    fn add(&self, words: &mut Words, stem: &str, flags: &str) -> Result<(), Unavailable> {
        let hidden = flags.contains('!');
        let source = if hidden { Source::Hidden } else { Source::Derived };
        insert(words, stem, if hidden { Source::Hidden } else { Source::Stem })?;
        let prefixes = || flags.bytes().filter_map(|id| self.prefixes.get(&id));
        for prefix in prefixes() {
            insert(words, &format!("{prefix}{stem}"), source)?;
        }
        for flag in flags.bytes().filter(|f| *f != b'!' && !self.prefixes.contains_key(f)) {
            let (cross, suffixes) = self.suffixes.get(&flag).ok_or(Unavailable)?;
            for rule in suffixes {
                if let Some(form) = rule.apply(stem) {
                    insert(words, &form, source)?;
                    if *cross {
                        for prefix in prefixes() {
                            insert(words, &format!("{prefix}{form}"), source)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn expand(affixes: &str, dictionary: &str) -> Result<Words, Unavailable> {
    let rules = Rules::parse(affixes)?;
    let mut lines = dictionary.lines();
    let count = lines.next().and_then(|s| s.parse::<usize>().ok()).ok_or(Unavailable)?;
    if count == 0 || lines.clone().count() != count {
        return Err(Unavailable);
    }
    let mut words = Words::with_capacity(count * 3);
    for row in lines {
        let (stem, flags) = row.split_once('/').unwrap_or((row, ""));
        if !stem.starts_with(|ch: char| ch.is_ascii_digit()) {
            rules.add(&mut words, stem, flags)?;
        }
    }
    if words.is_empty() {
        return Err(Unavailable);
    }
    Ok(words)
}
