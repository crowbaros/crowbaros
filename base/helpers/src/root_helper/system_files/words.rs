use super::groups::JOINED;
use super::{Change, SystemFilesAct};
use crate::root_helper::quote::quote_in_order;
use crowbar_ipc::root_helper::{ActRow, ActWords, SystemFile, SystemFileMode, SystemFilesGroupKept};

const MAX_ROWS: usize = 16;

const COMES: &str = "These are the files of the release CrowbarOS lists. Only root can change them.";
const GOES: &str = "The folder goes with all it holds. What the app keeps in a home stays there.";
const IN_A_GROUP: &str =
    "Each of these runs in a group of its own, so the app can tell it from other programs. None runs as root.";
const NOT_LISTED: &str = "CrowbarOS did not put these in the folder. They go with it.";

pub(super) fn title(act: &SystemFilesAct) -> String {
    let named = |version: Option<&str>| match version {
        Some(version) => format!("{} {version}", act.title),
        None => act.title.clone(),
    };
    match &act.change {
        Change::Install { release, .. } => {
            format!("Install {} for the whole machine", named(Some(&release.version)))
        }
        Change::Remove { release } => {
            let version = release.as_ref().map(|release| release.version.as_str());
            format!("Remove {} from the whole machine", named(version))
        }
    }
}

fn files(act: &SystemFilesAct) -> &[SystemFile] {
    match &act.change {
        Change::Install { release, .. } => &release.files,
        Change::Remove { release } => release.as_ref().map_or(&[], |release| &release.files),
    }
}

pub(super) fn what_changes(act: &SystemFilesAct) -> ActWords {
    let group = |label: &'static str| move |group: &String| ActRow::machine(label, group.clone());
    let mut rows = vec![
        ActRow::machine("Folder", act.folder.clone()),
        ActRow::words("Files", files(act).len().to_string()),
    ];
    if let Change::Install {
        replaces: Some(version),
        ..
    } = &act.change
    {
        rows.push(ActRow::machine("Replaces", version.clone()));
    }
    let groups = &act.groups;
    rows.extend(groups.adds.iter().map(group("Adds the group")));
    rows.extend(groups.uses.iter().map(group("Uses the group")));
    let joined = |group: &String| ActRow::words("Uses the group", format!("{group}, and {JOINED}"));
    rows.extend(groups.joined.iter().map(joined));
    rows.extend(groups.removes.iter().map(group("Removes the group")));
    let keeps =
        |kept: &SystemFilesGroupKept| ActRow::words("Keeps the group", format!("{}, since {}", kept.name, kept.why));
    rows.extend(groups.keeps.iter().map(keeps));
    let sentence = match &act.change {
        Change::Install { .. } => COMES,
        Change::Remove { .. } => GOES,
    };
    ActWords {
        title: title(act),
        sentence: Some(sentence.into()),
        rows,
    }
}

fn sections(app: &str, title: &str, sentence: Option<&str>, rows: Vec<ActRow>) -> Vec<ActWords> {
    rows.chunks(MAX_ROWS)
        .enumerate()
        .map(|(number, rows)| ActWords {
            title: if number == 0 {
                format!("{app}: {title}")
            } else {
                format!("{app}: {title}, continued")
            },
            sentence: sentence.filter(|_| number == 0).map(str::to_string),
            rows: rows.to_vec(),
        })
        .collect()
}

pub(super) fn each_file(act: &SystemFilesAct) -> Vec<ActWords> {
    let (in_a_group, of_root): (Vec<_>, Vec<_>) = files(act)
        .iter()
        .partition(|file| file.mode == SystemFileMode::GroupProgram);
    let in_a_group = in_a_group
        .into_iter()
        .map(|file| ActRow::machine(&format!("{}, {}", file.mode.as_str(), file.group), file.path.clone()));
    let of_root = of_root
        .into_iter()
        .map(|file| ActRow::machine(file.mode.as_str(), file.path.clone()));
    let others = act
        .others
        .iter()
        .map(|path| ActRow::machine("Removes", quote_in_order(path)));
    [
        sections(
            &act.title,
            "files with a group's permissions",
            Some(IN_A_GROUP),
            in_a_group.collect(),
        ),
        sections(
            &act.title,
            "files not in CrowbarOS's list",
            Some(NOT_LISTED),
            others.collect(),
        ),
        sections(&act.title, "files and their permissions", None, of_root.collect()),
    ]
    .concat()
}
