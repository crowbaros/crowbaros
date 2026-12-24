use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crate::sys::local_date;
use crowbar_protocol::lever::{
    ClientRequest, FindNotes, ForgetNote, FoundNotes, KeepNote, NoteDraft, NoteKind, ProjectNote, Reply,
};
use std::io::Result;

pub(crate) const USAGE: &str = "Use notes PROJECT [--search WORDS] [--kind KIND], notes PROJECT add KIND [--source S] TEXT, notes PROJECT edit NOTE --expect REV [--kind KIND] [--source S|--no-source] [TEXT] or notes PROJECT forget NOTE --expect REV. KIND is decision, fact, question or reference.";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NoteCommand {
    Find(FindNotes),
    Add(KeepNote),
    Edit(NoteEdit),
    Forget(ForgetNote),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NoteEdit {
    project: String,
    note: String,
    expected: u64,
    kind: Option<NoteKind>,
    source: Option<String>,
    text: Option<String>,
}

#[derive(Default)]
struct Options {
    search: Option<String>,
    kind: Option<NoteKind>,
    source: Option<String>,
    expected: Option<u64>,
    words: Vec<String>,
}

fn options(mut args: &[String]) -> Option<Options> {
    let mut found = Options::default();
    while let Some((first, rest)) = args.split_first() {
        args = rest;
        if first == "--" {
            found.words.extend(rest.iter().cloned());
            break;
        }
        if first == "--no-source" && found.source.is_none() {
            found.source = Some(String::new());
            continue;
        }
        if !first.starts_with("--") {
            found.words.push(first.clone());
            continue;
        }
        let (value, rest) = rest.split_first()?;
        args = rest;
        match first.as_str() {
            "--search" if found.search.is_none() => found.search = Some(value.clone()),
            "--kind" if found.kind.is_none() => found.kind = Some(NoteKind::parse(value)?),
            "--source" if found.source.is_none() => found.source = Some(value.clone()),
            "--expect" if found.expected.is_none() => found.expected = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    Some(found)
}

pub(crate) fn parse(args: &[String]) -> Option<NoteCommand> {
    let (project, rest) = args.split_first()?;
    if project.trim().is_empty() || project.starts_with('-') {
        return None;
    }
    let project = project.clone();
    let act = rest.first().filter(|word| !word.starts_with('-')).map(String::as_str);
    let mut given = options(if act.is_some() { &rest[1..] } else { rest })?;
    let words = std::mem::take(&mut given.words);
    match (act, words.as_slice(), given) {
        (
            None,
            [],
            Options {
                search,
                kind,
                source: None,
                expected: None,
                ..
            },
        ) => Some(NoteCommand::Find(FindNotes { project, search, kind })),
        (
            Some("add"),
            [kind, text],
            Options {
                search: None,
                kind: None,
                source,
                expected: None,
                ..
            },
        ) => Some(NoteCommand::Add(KeepNote {
            project,
            draft: NoteDraft {
                kind: NoteKind::parse(kind)?,
                text: text.clone(),
                source,
            },
            ..KeepNote::default()
        })),
        (
            Some("edit"),
            [note, text @ ..],
            Options {
                search: None,
                kind,
                source,
                expected: Some(expected),
                ..
            },
        ) if text.len() <= 1 && (kind.is_some() || source.is_some() || !text.is_empty()) => {
            Some(NoteCommand::Edit(NoteEdit {
                project,
                note: note.clone(),
                expected,
                kind,
                source,
                text: text.first().cloned(),
            }))
        }
        (
            Some("forget"),
            [note],
            Options {
                search: None,
                kind: None,
                source: None,
                expected: Some(expected_revision),
                ..
            },
        ) => Some(NoteCommand::Forget(ForgetNote {
            project,
            note: note.clone(),
            expected_revision,
            request: None,
        })),
        _ => None,
    }
}

fn markdown(note: &ProjectNote) -> String {
    let mut about = format!("`{}` · revision {}", plain(&note.id), note.revision);
    if note.from_agent {
        about.push_str(" · suggested by the Agent");
    }
    let (first, last) = (local_date(note.created), local_date(note.updated));
    if last != first {
        about.push_str(" · corrected ");
        about.push_str(&last);
    }
    let mut text = format!("## {} · {first}\n\n{}\n\n{about}", note.kind.label(), plain(&note.text));
    if note.source_unavailable {
        text.push_str("\n\nSource: a message that is no longer available in this project");
    } else if let Some(source) = &note.source {
        text.push_str("\n\nSource: ");
        text.push_str(&plain(source));
    }
    text
}

fn find(lever: &mut Connection, query: &FindNotes) -> Result<Option<FoundNotes>> {
    let reply = lever.request(&ClientRequest::ProjectNotes(query.clone()))?;
    if let Reply::ProjectNotes(found) = reply {
        return Ok(Some(found));
    }
    refused(&reply);
    Ok(None)
}

fn show(lever: &mut Connection, query: &FindNotes) -> Result<Ended> {
    let Some(found) = find(lever, query)? else {
        return Ok(Ended::Failed);
    };
    if found.total == 0 {
        eprintln!("No notes yet. Keep one with crowbar-agent notes PROJECT add decision TEXT.");
        return Ok(Ended::Done);
    }
    if found.notes.is_empty() {
        match found.total {
            1 => eprintln!("The only note does not match."),
            total => eprintln!("None of the {total} notes matches."),
        }
        return Ok(Ended::Done);
    }
    println!("# Notes for {}", plain(&found.name));
    for note in &found.notes {
        println!("\n{}", markdown(note));
    }
    Ok(Ended::Done)
}

fn changed(note: Option<&ProjectNote>) {
    match note {
        Some(note) => eprintln!(
            "crowbar-agent: The note changed since you read it. Nothing was saved. It now says:\n\n{}",
            markdown(note)
        ),
        None => eprintln!("crowbar-agent: That note is no longer kept in this project."),
    }
}

fn keep(lever: &mut Connection, request: KeepNote) -> Result<Ended> {
    match lever.request(&ClientRequest::KeepNote(request))? {
        Reply::NoteKept { note, .. } => {
            println!("{}", markdown(&note));
            Ok(Ended::Done)
        }
        Reply::NoteChanged { now, .. } => {
            changed(now.as_ref());
            Ok(Ended::Failed)
        }
        reply => {
            refused(&reply);
            Ok(Ended::Failed)
        }
    }
}

fn edit(lever: &mut Connection, change: &NoteEdit) -> Result<Ended> {
    let query = FindNotes {
        project: change.project.clone(),
        ..FindNotes::default()
    };
    let Some(found) = find(lever, &query)? else {
        return Ok(Ended::Failed);
    };
    let now = found.notes.iter().find(|note| note.id == change.note);
    let Some(note) = now.filter(|note| note.revision == change.expected) else {
        changed(now);
        return Ok(Ended::Failed);
    };
    let mut draft = note.draft();
    if let Some(kind) = change.kind {
        draft.kind = kind;
    }
    if let Some(text) = &change.text {
        draft.text.clone_from(text);
    }
    if let Some(source) = &change.source {
        draft.source = Some(source.clone());
    }
    keep(
        lever,
        KeepNote {
            project: found.project,
            note: Some(change.note.clone()),
            expected_revision: Some(change.expected),
            draft,
            ..KeepNote::default()
        },
    )
}

fn forget(lever: &mut Connection, request: &ForgetNote) -> Result<Ended> {
    match lever.request(&ClientRequest::ForgetNote(request.clone()))? {
        Reply::NoteForgotten { .. } => {
            eprintln!("Forgotten. The thread it came from and a conversation that already read it keep what they say.");
            Ok(Ended::Done)
        }
        Reply::NoteChanged { now, .. } => {
            changed(now.as_ref());
            Ok(Ended::Failed)
        }
        reply => {
            refused(&reply);
            Ok(Ended::Failed)
        }
    }
}

pub(crate) fn execute(lever: &mut Connection, command: &NoteCommand) -> Result<Ended> {
    match command {
        NoteCommand::Find(query) => show(lever, query),
        NoteCommand::Add(request) => keep(lever, request.clone()),
        NoteCommand::Edit(change) => edit(lever, change),
        NoteCommand::Forget(request) => forget(lever, request),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Option<NoteCommand> {
        parse(&args.iter().map(ToString::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn each_act_names_what_it_needs() {
        assert_eq!(
            read(&["Book", "--kind", "fact", "--search", "two words"]),
            Some(NoteCommand::Find(FindNotes {
                project: "Book".into(),
                search: Some("two words".into()),
                kind: Some(NoteKind::Fact),
            }))
        );
        let Some(NoteCommand::Add(added)) = read(&["Book", "add", "decision", "--source", "plan.md", "--", "--fast"])
        else {
            panic!("add was not read");
        };
        assert_eq!((added.note, added.expected_revision), (None, None));
        assert_eq!(
            (added.draft.text.as_str(), added.draft.source.as_deref()),
            ("--fast", Some("plan.md"))
        );
        let Some(NoteCommand::Edit(edit)) = read(&["Book", "edit", "n-1", "--expect", "2", "--no-source"]) else {
            panic!("edit was not read");
        };
        assert_eq!((edit.expected, edit.source.as_deref(), edit.text), (2, Some(""), None));
        assert!(matches!(
            read(&["Book", "forget", "n-1", "--expect", "2"]),
            Some(NoteCommand::Forget(_))
        ));
        for wrong in [
            &[][..],
            &["--kind", "fact"],
            &["Book", "--kind", "rule"],
            &["Book", "--kind"],
            &["Book", "words"],
            &["Book", "add", "rule", "Text"],
            &["Book", "add", "fact"],
            &["Book", "add", "fact", "Two", "texts"],
            &["Book", "edit", "n-1", "Text"],
            &["Book", "edit", "n-1", "--expect", "2"],
            &["Book", "forget", "n-1"],
            &["Book", "forget", "n-1", "--expect", "two"],
        ] {
            assert_eq!(read(wrong), None, "{wrong:?}");
        }
    }
}
