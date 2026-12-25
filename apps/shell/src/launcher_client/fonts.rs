// SPDX-License-Identifier: MIT
//! Gets the files of the person's fonts from the launcher service, since the shell's account
//! cannot read them itself.

use super::LauncherClient;
use anyhow::{Result, bail, ensure};
use crowbar_ipc::line::read_buffered_bounded_bytes;
use crowbar_protocol::launcher::{FontFiles, MAX_FONT_BYTES, MAX_FONT_FILES, MAX_FONT_HEADER_BYTES, Reply};
use crowbar_theme::fontconfig::is_font;
use crowbar_ui::NoFont;
use std::io::{BufReader, Read};

pub(crate) fn install(launcher: &LauncherClient, cx: &mut gpui::App) {
    if !launcher.is_configured() {
        return;
    }
    let launcher = launcher.clone();
    cx.set_global(crowbar_ui::FontFiles::new(move |family| {
        launcher.desktop_font(family).and_then(read).unwrap_or_else(|error| {
            log::warn!("Reading the font {family}: {error}");
            Err(NoFont::NotNow)
        })
    }));
}

fn read(source: impl Read) -> Result<Result<Vec<Vec<u8>>, NoFont>> {
    let mut reader = BufReader::new(source);
    let line = read_buffered_bounded_bytes(&mut reader, MAX_FONT_HEADER_BYTES, false)?;
    let files = match serde_json::from_slice::<Reply<FontFiles>>(&line)? {
        Reply::Accepted(files) => files,
        Reply::Refused(error) => bail!("Launcher service: {error}"),
    };
    if files.unusable {
        return Ok(Err(NoFont::Unusable));
    }
    let whole = files
        .bytes
        .iter()
        .try_fold(0, |sum: u64, bytes| sum.checked_add(*bytes));
    ensure!(
        files.bytes.len() <= MAX_FONT_FILES && whole.is_some_and(|whole| whole <= MAX_FONT_BYTES),
        "Too much font data"
    );
    let mut fonts = Vec::with_capacity(files.bytes.len());
    for bytes in files.bytes {
        let mut font = Vec::new();
        reader.by_ref().take(bytes).read_to_end(&mut font)?;
        ensure!(font.len() as u64 == bytes, "Short font data");
        if !is_font(&font) {
            return Ok(Err(NoFont::Unusable));
        }
        fonts.push(font);
    }
    ensure!(reader.read(&mut [0])? == 0, "Trailing font data");
    Ok(Ok(fonts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::line::write_json_line;
    use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
    use crowbar_theme::typography::FontName;
    use serde_json::{Value, json};
    use std::{io::Write, os::unix::net::UnixListener};

    fn asked(reply: Value, bytes: &[u8]) -> Result<Vec<Vec<u8>>, NoFont> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher");
        let listener = UnixListener::bind(&path).unwrap();
        let bytes = bytes.to_vec();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let line = read_buffered_bounded_bytes(&mut reader, MAX_SHELL_REQUEST_BYTES, false).unwrap();
            let request: Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(request, json!({"op": "desktop_font", "family": "Fira Code"}));
            write_json_line(&mut socket, &reply).unwrap();
            let _ = socket.write_all(&bytes);
        });
        let client = LauncherClient::with_socket(path);
        let got = client.desktop_font(FontName::new("Fira Code").unwrap()).and_then(read);
        peer.join().unwrap();
        got.unwrap_or(Err(NoFont::NotNow))
    }

    #[test]
    fn the_shell_takes_only_whole_fonts_within_the_bounds_and_asks_again_after_anything_odd() {
        let (one, two) = (b"OTTOone".to_vec(), b"true two".to_vec());
        let both = [&one[..], &two].concat();
        let sizes = |bytes: &[u64]| json!({"ok": true, "bytes": bytes});
        assert_eq!(asked(sizes(&[7, 8]), &both), Ok(vec![one, two]));
        assert_eq!(asked(sizes(&[]), b""), Ok(Vec::new()));
        for (reply, bytes, refusal) in [
            (
                json!({"ok": true, "bytes": [], "unusable": true}),
                &b""[..],
                NoFont::Unusable,
            ),
            (sizes(&[7]), b"words..", NoFont::Unusable),
            (sizes(&[7, 9]), &both, NoFont::NotNow),
            (sizes(&[7]), &both, NoFont::NotNow),
            (sizes(&[1; MAX_FONT_FILES + 1]), &both, NoFont::NotNow),
            (sizes(&[MAX_FONT_BYTES, 1]), &both, NoFont::NotNow),
            (sizes(&[u64::MAX, u64::MAX]), &both, NoFont::NotNow),
            (
                json!({"ok": false, "error": "The desktop does not use this font."}),
                b"",
                NoFont::NotNow,
            ),
        ] {
            assert_eq!(asked(reply.clone(), bytes), Err(refusal), "{reply}");
        }
    }
}
