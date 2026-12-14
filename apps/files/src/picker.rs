// SPDX-License-Identifier: MIT
mod save;
use crate::{
    FilesApp,
    state::{Location, Pane},
};
use crowbar_protocol::picker::{Picker, Selection};
use crowbar_ui::{ButtonVariant, TEXT_BODY, UiPalette, button, compact};
use gpui::{Context, Div, Window, div, prelude::*, px, rgb};
pub(crate) use save::SaveForm;
use std::{
    io::{self, Write},
    path::Path,
};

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

fn write_once(output: &mut Option<impl Write>, paths: &[&Path]) -> io::Result<()> {
    if let Some(mut writer) = output.take() {
        serde_json::to_writer(&mut writer, &encode(paths))?;
        writer.flush()?;
    }
    Ok(())
}

impl FilesApp {
    pub(crate) fn finish_picker(output: &mut Option<io::Stdout>, paths: &[&Path], cx: &mut Context<Self>) {
        if let Err(error) = write_once(output, paths) {
            log::error!("Files could not return the selection: {error}");
        }
        cx.quit();
    }

    pub(crate) fn accept_picker(&mut self, cx: &mut Context<Self>) {
        if self.save_form.is_some() {
            self.check_destination(false, cx);
            return;
        }
        let Some(spec) = &self.picker else { return };
        let paths = selection(self.controller.pane(), spec);
        if paths.is_empty() || self.controller.prompt.is_some() || self.controller.overlay.is_some() {
            return;
        }
        Self::finish_picker(&mut self.picker_output, &paths, cx);
    }

    pub(crate) fn picker_bar(&self, spec: &Picker, window: &Window, p: UiPalette, cx: &mut Context<Self>) -> Div {
        let paths = selection(self.controller.pane(), spec);
        let count = paths.len();
        let pane = self.controller.pane();
        let saving = self.save_form.as_ref();
        let enabled = saving.map_or(count > 0, |form| form.can_save(pane, cx))
            && self.controller.prompt.is_none()
            && self.controller.overlay.is_none();
        let summary = match count {
            0 if spec.directory => "Select a folder".to_string(),
            0 if spec.multiple => "Select one or more files".to_string(),
            0 => "Select a file".to_string(),
            1 => paths[0]
                .file_name()
                .map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned()),
            n => format!("{n} selected"),
        };
        let row = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.))
            .px(px(16.))
            .py(px(10.))
            .bg(rgb(p.surface))
            .child(match saving {
                Some(form) => form.field(pane, window, p, cx),
                None => div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(TEXT_BODY))
                    .child(summary),
            })
            .when(saving.is_none() && enabled && count == 1 && !spec.directory, |d| {
                d.child(compact::shortcut("Space", "Preview", p))
            })
            .when(saving.is_none() && enabled && (spec.directory || count > 1), |d| {
                d.child(compact::keycap("Ctrl+Enter", p))
            })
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
                .map(|b| compact::quiet_action(b, p))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.picker_output = None;
                    cx.quit();
                })),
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
                .h(px(32.))
                .px_3()
                .rounded(px(7.))
                .max_w(px(240.))
                .truncate()
                .when(!enabled, |b| {
                    b.bg(rgb(p.surface))
                        .border_color(rgb(p.line))
                        .text_color(rgb(p.muted))
                        .opacity(1.)
                })
                .when(enabled, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.accept_picker(cx)))
                }),
            );
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .when_some(
                saving.and_then(|form| form.review_bar(pane, window, p, cx)),
                gpui::ParentElement::child,
            )
            .child(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ListingOptions, load_location};
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

    #[test]
    fn repeated_confirmation_flushes_one_response_and_cancellation_writes_nothing() {
        let mut bytes = Vec::new();
        let mut buffered = io::BufWriter::new(&mut bytes);
        let mut output = Some(&mut buffered);
        write_once(&mut output, &[Path::new("/tmp/first")]).unwrap();
        write_once(&mut output, &[Path::new("/tmp/second")]).unwrap();
        assert!(buffered.buffer().is_empty());
        let result: Selection = serde_json::from_slice(buffered.get_ref()).unwrap();
        assert_eq!(result.uris, ["file:///tmp/first"]);
        let mut cancelled: Option<&mut Vec<u8>> = None;
        write_once(&mut cancelled, &[Path::new("/tmp/late")]).unwrap();
        assert!(cancelled.is_none());
    }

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
            wayland_parent: None,
            save_name: None,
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
        pane.move_selection(1);
        assert_eq!(pane.selected, Some(0));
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
