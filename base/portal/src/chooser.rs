// SPDX-License-Identifier: MIT
use async_process::{Command, Stdio};
use crowbar_protocol::picker::{PICK, Picker, Selection};
use futures_lite::io::AsyncWriteExt;
use std::collections::HashMap;
use zbus::{Connection, fdo};
use zvariant::{OwnedObjectPath, OwnedValue, Value};

type Options = HashMap<String, OwnedValue>;
const GTK: &str = "org.freedesktop.impl.portal.desktop.gtk";
const PATH: &str = "/org/freedesktop/portal/desktop";

pub(crate) struct FileChooser(pub(crate) Box<dyn Fn() -> Command + Send + Sync>);

impl Default for FileChooser {
    fn default() -> Self {
        Self(Box::new(|| Command::new("/usr/local/bin/crowbaros-files")))
    }
}

enum Request {
    Files(async_channel::Sender<()>),
    Gtk(Connection, OwnedObjectPath),
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    async fn close(&self) -> fdo::Result<()> {
        match self {
            Self::Files(cancel) => {
                let _ = cancel.try_send(());
            }
            Self::Gtk(bus, handle) => {
                bus.call_method(
                    Some(GTK),
                    handle,
                    Some("org.freedesktop.impl.portal.Request"),
                    "Close",
                    &(),
                )
                .await?;
            }
        }
        Ok(())
    }
}

fn accept_label(label: &str, fallback: &str) -> String {
    let mut chars = label.chars().peekable();
    let mut text = String::new();
    while let Some(c) = chars.next() {
        if c != '_' || chars.next_if_eq(&'_').is_some() {
            text.push(c);
        }
    }
    if text.trim().is_empty() { fallback.into() } else { text }
}

fn picker(method: &str, parent: &str, title: &str, options: &Options) -> Option<Picker> {
    let save_name = match method {
        "OpenFile" => None,
        "SaveFile" => {
            let name = options
                .get("current_name")
                .map_or(Some(""), |v| <&str>::try_from(v).ok())?;
            if name.len() > 255
                || name.contains('/')
                || name.chars().any(char::is_control)
                || matches!(name, "." | "..")
            {
                return None;
            }
            Some(name.to_owned())
        }
        _ => return None,
    };
    let wayland_parent = if parent.is_empty() {
        None
    } else {
        let handle = parent.strip_prefix("wayland:")?;
        if handle.is_empty() || handle.len() > 4096 || handle.chars().any(char::is_control) {
            return None;
        }
        Some(handle.to_owned())
    };
    if options.get("modal").is_some_and(|v| bool::try_from(v) != Ok(true)) {
        return None;
    }
    if ["filters", "choices", "current_filter", "current_file"]
        .iter()
        .any(|k| options.contains_key(*k))
    {
        return None;
    }
    let flag = |key: &str| options.get(key).and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
    if save_name.is_some() && (flag("directory") || flag("multiple")) {
        return None;
    }
    let fallback = if save_name.is_some() { "Save" } else { "Open" };
    let accept = options
        .get("accept_label")
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or(fallback);
    let folder = options
        .get("current_folder")
        .and_then(|v| Vec::<u8>::try_from(v.try_clone().ok()?).ok())
        .and_then(|mut bytes| {
            if bytes.last() == Some(&0) {
                bytes.pop();
            }
            (bytes.starts_with(b"/") && !bytes.contains(&0)).then_some(bytes)
        });
    if options.contains_key("current_folder") && folder.is_none() {
        return None;
    }
    Some(Picker {
        title: title.to_owned(),
        accept: accept_label(accept, fallback),
        save_name,
        multiple: flag("multiple"),
        directory: flag("directory"),
        folder,
        wayland_parent,
    })
}

fn response(bytes: &[u8], multiple: bool) -> fdo::Result<(u32, Options)> {
    if bytes.is_empty() {
        return Ok((1, Options::new()));
    }
    let selection: Selection = serde_json::from_slice(bytes).map_err(|e| fdo::Error::Failed(e.to_string()))?;
    if selection.uris.is_empty()
        || (!multiple && selection.uris.len() != 1)
        || selection.uris.iter().any(|uri| !uri.starts_with("file:///"))
    {
        return Err(fdo::Error::Failed("Invalid Files selection".into()));
    }
    let uris = OwnedValue::try_from(Value::from(selection.uris)).map_err(|e| fdo::Error::Failed(e.to_string()))?;
    Ok((0, HashMap::from([("uris".into(), uris)])))
}

async fn files(
    mut command: Command,
    spec: Picker,
    cancelled: async_channel::Receiver<()>,
) -> fdo::Result<(u32, Options)> {
    let input = serde_json::to_vec(&spec).map_err(|e| fdo::Error::Failed(e.to_string()))?;
    let mut child = command
        .arg(PICK)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| fdo::Error::Failed(e.to_string()))?;
    futures_lite::future::race(
        async {
            let mut pipe = child
                .stdin
                .take()
                .ok_or_else(|| fdo::Error::Failed("No picker input".into()))?;
            pipe.write_all(&input)
                .await
                .map_err(|e| fdo::Error::Failed(e.to_string()))?;
            drop(pipe);
            let output = child.output().await.map_err(|e| fdo::Error::Failed(e.to_string()))?;
            if !output.status.success() {
                return Err(fdo::Error::Failed("Files failed to open the picker".into()));
            }
            response(&output.stdout, spec.multiple)
        },
        async {
            let _ = cancelled.recv().await;
            Ok((1, Options::new()))
        },
    )
    .await
}

async fn choose(
    chooser: &FileChooser,
    bus: &Connection,
    method: &str,
    handle: OwnedObjectPath,
    (app, parent, title): (&str, &str, &str),
    options: Options,
) -> fdo::Result<(u32, Options)> {
    let spec = picker(method, parent, title, &options);
    let (cancel, cancelled) = async_channel::bounded(1);
    let request = if spec.is_some() {
        Request::Files(cancel)
    } else {
        Request::Gtk(bus.clone(), handle.clone())
    };
    let server = bus.object_server();
    if !server.at(&handle, request).await? {
        return Err(fdo::Error::Failed("Duplicate file chooser request".into()));
    }
    let result = if let Some(spec) = spec {
        files((chooser.0)(), spec, cancelled).await
    } else {
        async {
            let reply = bus
                .call_method(
                    Some(GTK),
                    PATH,
                    Some("org.freedesktop.impl.portal.FileChooser"),
                    method,
                    &(&handle, app, parent, title, options),
                )
                .await?;
            Ok(reply.body().deserialize()?)
        }
        .await
    };
    server.remove::<Request, _>(&handle).await?;
    result
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        4
    }

    async fn open_file(
        &self,
        #[zbus(connection)] bus: &Connection,
        handle: OwnedObjectPath,
        app: &str,
        parent: &str,
        title: &str,
        options: Options,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        choose(self, bus, "OpenFile", handle, (app, parent, title), options).await
    }
    async fn save_file(
        &self,
        #[zbus(connection)] bus: &Connection,
        handle: OwnedObjectPath,
        app: &str,
        parent: &str,
        title: &str,
        options: Options,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        choose(self, bus, "SaveFile", handle, (app, parent, title), options).await
    }
    async fn save_files(
        &self,
        #[zbus(connection)] bus: &Connection,
        handle: OwnedObjectPath,
        app: &str,
        parent: &str,
        title: &str,
        options: Options,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        choose(self, bus, "SaveFiles", handle, (app, parent, title), options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_labels_decode_mnemonics_and_always_have_visible_text() {
        for (raw, expected) in [
            ("O_pen", "Open"),
            ("Attach _Files", "Attach Files"),
            ("__", "_"),
            ("Save __as", "Save _as"),
            ("_", "Open"),
            ("", "Open"),
            ("  ", "Open"),
        ] {
            assert_eq!(accept_label(raw, "Open"), expected);
        }
    }

    #[test]
    fn folder_hints_preserve_bytes_and_special_dialogs_stay_with_gtk() {
        let mut options = Options::from([
            ("directory".into(), OwnedValue::from(true)),
            (
                "current_folder".into(),
                OwnedValue::try_from(Value::from(b"/tmp/\xff\0".to_vec())).unwrap(),
            ),
        ]);
        let spec = picker("OpenFile", "", "Select folder", &options).unwrap();
        assert!(spec.directory && !spec.multiple);
        assert_eq!(spec.folder.unwrap(), b"/tmp/\xff");
        assert_eq!(spec.accept, "Open");
        for key in ["filters", "current_filter", "choices"] {
            options.insert(key.into(), OwnedValue::from(true));
            assert!(picker("OpenFile", "wayland:parent", "Open", &options).is_none());
            options.remove(key);
        }
    }

    #[test]
    fn only_supported_wayland_parents_reach_files() {
        for parent in [
            "x11:1",
            "wayland:",
            "wayland:broken\n",
            &format!("wayland:{}", "a".repeat(4097)),
        ] {
            assert!(picker("OpenFile", parent, "Open", &Options::new()).is_none());
        }
        let modal = Options::from([("modal".into(), OwnedValue::from(true))]);
        let spec = picker("OpenFile", "wayland:token", "Open", &modal).unwrap();
        assert_eq!(spec.wayland_parent.as_deref(), Some("token"));
    }

    #[test]
    fn save_is_one_suggested_name_and_extra_options_reach_gtk() {
        let mut options = Options::new();
        assert!(picker("SaveFiles", "", "Export", &options).is_none());
        assert_eq!(
            picker("SaveFile", "", "Save", &options).unwrap().save_name.as_deref(),
            Some("")
        );
        for key in [
            "current_file",
            "filters",
            "choices",
            "current_filter",
            "multiple",
            "directory",
        ] {
            options.insert(key.into(), OwnedValue::from(true));
            assert!(picker("SaveFile", "wayland:x", "Save", &options).is_none());
            options.remove(key);
        }
        for invalid in [b"relative".as_slice(), b"/bad\0folder\0", b""] {
            options.insert(
                "current_folder".into(),
                OwnedValue::try_from(Value::from(invalid.to_vec())).unwrap(),
            );
            assert!(picker("SaveFile", "", "Save", &options).is_none());
        }
        options.remove("current_folder");
        for invalid in ["folder/file", "..", ".", "a\nb", &"x".repeat(256)] {
            options.insert(
                "current_name".into(),
                OwnedValue::try_from(Value::from(invalid)).unwrap(),
            );
            assert!(picker("SaveFile", "", "Save", &options).is_none());
        }
    }

    #[test]
    fn empty_output_cancels_and_bad_selections_fail_closed() {
        assert_eq!(response(&[], true).unwrap(), (1, Options::new()));
        assert!(response(br#"{"uris":["file:///tmp/a","file:///tmp/b"]}"#, false).is_err());
        assert!(response(br#"{"uris":["https://example.org"]}"#, true).is_err());
        assert!(response(br#"{"uris":[]}"#, true).is_err());
        assert!(response(b"invalid", true).is_err());
    }
}
