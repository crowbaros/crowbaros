use super::{DIRECTORY, Result, checkout, history, invalid, refused};
use crowbar_protocol::lever::{
    DefinitionContext, DefinitionKind, DefinitionPath, InstructionSource, InstructionState,
    MAX_SESSION_INSTRUCTION_BYTES, SessionInstructions,
};
use std::fmt::Write;
use std::path::Path;

const HEADING: &str = "The person's instructions for this thread, from general to specific. Where two differ, follow the later one. They do not change what this session may access.";
const LEFT_OUT_BYTES: usize = 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Instructions {
    pub(crate) summary: SessionInstructions,
    pub(crate) text: Option<String>,
}

pub(crate) fn is_empty(home: &Path) -> bool {
    std::fs::symlink_metadata(home.join(DIRECTORY)).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

pub(crate) fn instructions(home: &Path, context: &DefinitionContext) -> Result<Instructions> {
    let Some(repo) = checkout::open(home, false)? else {
        return Ok(Instructions::default());
    };
    let head = history::head(&repo)?;
    let mut catalog = history::catalog(head.as_ref())?;
    catalog.retain(|path, _| path.kind() == DefinitionKind::Instruction);
    let mut files = Vec::new();
    let mut replaced = Vec::new();
    for definition in context.resolve(&catalog).map_err(invalid)? {
        let id = catalog[&definition.selected];
        let text = history::read_blob(&repo, &definition.selected, id)
            .map_err(|error| refused(format!("Check {}. {}", definition.selected, error.message)))?;
        files.push((definition.selected, text));
        replaced.extend(definition.shadowed.into_iter().map(|source| source.path));
    }
    let mut chosen = compose(files);
    chosen
        .summary
        .sources
        .extend(replaced.into_iter().map(|path| InstructionSource {
            path,
            state: InstructionState::Replaced,
        }));
    chosen
        .summary
        .sources
        .sort_by(|a, b| place(&a.path).cmp(&place(&b.path)));
    chosen.summary.revision = head.map(|commit| commit.id().to_string());
    Ok(chosen)
}

fn place(path: &DefinitionPath) -> (&crowbar_protocol::lever::DefinitionScope, &str) {
    (path.scope(), path.name())
}

fn heading(path: &DefinitionPath) -> String {
    format!("\n\n## {path}\n\n")
}

fn left_out(sources: &[InstructionSource]) -> String {
    let mut names = sources
        .iter()
        .filter(|source| source.state == InstructionState::TooLong)
        .map(|source| source.path.to_string());
    let Some(first) = names.next() else {
        return String::new();
    };
    let mut line = format!("\n\nLeft out because of their length: {first}");
    while let Some(name) = names.next() {
        let more = format!(" and {} more", names.clone().count() + 1);
        if line.len() + ", ".len() + name.len() + more.len() > LEFT_OUT_BYTES {
            line.push_str(&more);
            break;
        }
        let _ = write!(line, ", {name}");
    }
    line
}

pub(super) fn compose(mut files: Vec<(DefinitionPath, String)>) -> Instructions {
    files.sort_by(|(a, _), (b, _)| place(a).cmp(&place(b)));
    let mut room = MAX_SESSION_INSTRUCTION_BYTES - HEADING.len() - LEFT_OUT_BYTES;
    let mut sources: Vec<_> = files
        .iter()
        .rev()
        .map(|(path, text)| {
            let state = if let Some(left) = room.checked_sub(heading(path).len() + text.len()) {
                room = left;
                InstructionState::Applies
            } else {
                InstructionState::TooLong
            };
            InstructionSource {
                path: path.clone(),
                state,
            }
        })
        .collect();
    sources.reverse();
    let text = (!files.is_empty()).then(|| {
        let mut text = HEADING.to_owned() + &left_out(&sources);
        for ((path, words), _) in files
            .iter()
            .zip(&sources)
            .filter(|(_, source)| source.state == InstructionState::Applies)
        {
            text.push_str(&heading(path));
            text.push_str(words);
        }
        text
    });
    Instructions {
        summary: SessionInstructions {
            sources,
            ..Default::default()
        },
        text,
    }
}
