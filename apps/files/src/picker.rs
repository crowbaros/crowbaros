// SPDX-License-Identifier: MIT
use crate::{
    FilesApp,
    state::{Location, Pane},
};
use crowbar_protocol::picker::{Picker, Selection};
use crowbar_ui::{ButtonVariant, TEXT_BODY, UiPalette, button};
use gpui::{Context, Div, Window, div, prelude::*, px, rgb};
use std::path::Path;

fn selection<'a>(pane: &'a Pane, spec: &Picker) -> Vec<&'a Path> {
    if pane.loading || pane.location.is_trash() || pane.error.is_some() {
        return vec![];
    }
    let entries = pane.selected_entries();
    if entries.is_empty()
        && spec.directory
        && let Location::Directory(dir) = &pane.location
    {
        return vec![dir];
    }
    if (!spec.multiple && entries.len() > 1) || entries.iter().any(|e| e.is_special || e.is_dir != spec.directory) {
        return vec![];
    }
    entries.into_iter().map(|entry| entry.path.as_path()).collect()
}

fn encode(paths: &[&Path]) -> Selection {
    Selection {
        uris: paths
            .iter()
            .map(|path| format!("file://{}", crowbar_fs::percent_encode_path(path)))
            .collect(),
    }
}

impl FilesApp {
    pub(crate) fn finish_picker(paths: &[&Path], cx: &mut Context<Self>) {
        if let Err(error) = serde_json::to_writer(std::io::stdout().lock(), &encode(paths)) {
            log::error!("Files could not return the selection: {error}");
        }
        cx.quit();
    }

    pub(crate) fn accept_picker(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = &self.picker else { return };
        let paths = selection(self.controller.pane(), spec);
        if paths.is_empty() || self.controller.prompt.is_some() || self.controller.overlay.is_some() {
            return;
        }
        Self::finish_picker(&paths, cx);
    }

    pub(crate) fn picker_bar(&self, spec: &Picker, window: &Window, p: UiPalette, cx: &mut Context<Self>) -> Div {
        let paths = selection(self.controller.pane(), spec);
        let count = paths.len();
        let enabled = count > 0 && self.controller.prompt.is_none() && self.controller.overlay.is_none();
        let summary = match count {
            0 if spec.directory => "Select a folder".to_string(),
            0 if spec.multiple => "Select one or more files".to_string(),
            0 => "Select a file".to_string(),
            1 => paths[0]
                .file_name()
                .map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned()),
            n => format!("{n} selected"),
        };
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.surface))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(TEXT_BODY))
                    .child(summary),
            )
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("Ctrl+Enter"),
            )
            .child(
                button(
                    "picker-cancel",
                    None,
                    "Cancel",
                    p,
                    window,
                    ButtonVariant::Secondary,
                    true,
                )
                .on_click(|_, _, cx| cx.quit()),
            )
            .child(
                button(
                    "picker-accept",
                    None,
                    spec.accept.clone(),
                    p,
                    window,
                    ButtonVariant::Primary,
                    enabled,
                )
                .when(enabled, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.accept_picker(cx)))
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ListingOptions, load_location};
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

    #[test]
    fn archives_and_non_utf8_names_return_as_files_only_after_a_valid_selection() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        fs::write(dir.join("a #.zip"), []).unwrap();
        fs::write(dir.join(OsStr::from_bytes(b"b\xff")), []).unwrap();
        fs::create_dir(dir.join("folder")).unwrap();
        std::os::unix::fs::symlink("missing", dir.join("broken")).unwrap();
        let mut pane = Pane::new(1, dir.to_owned());
        pane.select_first_on_load = false;
        let gen_id = pane.begin_reload(None);
        pane.apply_load(gen_id, load_location(&pane.location, dir, ListingOptions::default()));
        let mut spec = Picker {
            title: "Attach files".into(),
            accept: "Attach".into(),
            multiple: true,
            directory: false,
            folder: None,
        };
        let index = |name: &str| pane.entries.iter().position(|e| e.name == name).unwrap();
        let broken = index("broken");
        let folder = index("folder");
        let zip = index("a #.zip");
        let other = pane
            .entries
            .iter()
            .position(|e| e.path.as_os_str().as_bytes().ends_with(b"b\xff"))
            .unwrap();
        assert!(selection(&pane, &spec).is_empty());
        spec.directory = true;
        assert_eq!(selection(&pane, &spec), [dir]);
        spec.directory = false;
        pane.select(broken, false, false);
        assert!(selection(&pane, &spec).is_empty());
        pane.select(folder, false, false);
        assert!(selection(&pane, &spec).is_empty());
        spec.directory = true;
        assert_eq!(selection(&pane, &spec), [dir.join("folder")]);
        spec.directory = false;
        pane.select(zip, false, false);
        pane.select(other, true, false);
        let uris = encode(&selection(&pane, &spec)).uris;
        assert_eq!(uris.len(), 2);
        assert!(uris.iter().any(|uri| uri.ends_with("/a%20%23.zip")));
        assert!(uris.iter().any(|uri| uri.ends_with("/b%FF")));
        spec.multiple = false;
        assert!(selection(&pane, &spec).is_empty());
        pane.select(zip, false, false);
        assert_eq!(selection(&pane, &spec), [dir.join("a #.zip")]);
        pane.begin_reload(None);
        assert!(selection(&pane, &spec).is_empty());
    }
}
