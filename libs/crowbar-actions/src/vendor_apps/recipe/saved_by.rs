use super::entry::Entry;
use super::render::toml_str;

const TABLE: &str = "[app]";

/// The recipe `<name>.toml` with `thread` noted as what saved it, in place of
/// any it named before, or with none for the person's own hand. The rest of its
/// text, `toml`, is kept as it was written.
pub fn saved_by(name: &str, mut entry: Entry, toml: String, thread: Option<&str>) -> (Entry, String) {
    if entry.app.thread.as_deref() == thread {
        return (entry, toml);
    }
    entry.app.thread = thread.map(str::to_owned);
    let noted = with_line(&toml, &entry);
    let is_the_same = Entry::parse(name, &noted).is_ok_and(|parsed| parsed == entry);
    let toml = if is_the_same { noted } else { entry.to_toml() };
    (entry, toml)
}

fn with_line(toml: &str, entry: &Entry) -> String {
    let line = entry
        .app
        .thread
        .as_deref()
        .map(|thread| format!("thread = {}\n", toml_str(thread)));
    let mut noted = String::with_capacity(toml.len() + 300);
    let (mut is_within, mut has_table) = (false, false);
    for text in toml.split_inclusive('\n') {
        let plain = text.trim();
        if plain.starts_with('[') {
            is_within = plain == TABLE;
        }
        let names_one = plain
            .strip_prefix("thread")
            .is_some_and(|rest| rest.trim_start().starts_with('='));
        if !(is_within && names_one) {
            noted.push_str(text);
        }
        if plain == TABLE {
            has_table = true;
            noted.extend(line.as_deref());
        }
    }
    if !has_table {
        entry.app.write_table(&mut noted);
    }
    noted
}
