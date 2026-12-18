// SPDX-License-Identifier: MIT

use crowbar_ipc::line::{read_buffered_request_line, write_json_line};
use crowbar_protocol::launcher::{
    EditPreview, EditReady, MAX_TRIAL_PALETTE_BYTES, PersonRequest, Reply, TrialCommand, TrialInfo,
};
use crowbar_theme::{ActiveTheme, wallpaper};
use std::{
    io::{BufReader, Read},
    os::unix::net::{UnixListener, UnixStream},
    thread::JoinHandle,
    time::Duration,
};

pub struct Preview {
    pub edit: EditPreview<ActiveTheme>,
    pub pixels: Vec<u8>,
    owner: UnixStream,
}

impl Preview {
    pub fn assert_released(mut self) {
        assert_eq!(self.owner.read(&mut [0]).unwrap(), 0);
    }
}

pub fn receive(listener: &UnixListener) -> JoinHandle<Preview> {
    let listener = listener.try_clone().unwrap();
    std::thread::spawn(move || {
        let (mut owner, _) = listener.accept().unwrap();
        owner.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut reader = BufReader::new(owner.try_clone().unwrap());
        let request = read_buffered_request_line(&mut reader, 512).unwrap();
        let request = serde_json::from_slice::<PersonRequest>(&request).unwrap();
        assert!(matches!(
            request,
            PersonRequest::ThemeTrial {
                command: TrialCommand::PreviewEdit {}
            }
        ));
        write_json_line(
            &mut owner,
            &Reply::Accepted(EditReady {
                wallpaper_revision: None,
            }),
        )
        .unwrap();
        let line = read_buffered_request_line(&mut reader, MAX_TRIAL_PALETTE_BYTES).unwrap();
        let edit: EditPreview<ActiveTheme> = serde_json::from_slice(&line).unwrap();
        assert!(edit.active.valid_preview());
        assert!(edit.wallpaper_bytes as usize <= wallpaper::MAX_FILE_BYTES);
        let mut pixels = vec![0; edit.wallpaper_bytes as usize];
        reader.read_exact(&mut pixels).unwrap();
        write_json_line(
            &mut owner,
            &Reply::Accepted(TrialInfo {
                trial_id: "d".repeat(32),
                sequence: 1,
                base_revision: edit.settings.base_revision,
                theme_id: edit.active.theme_id.clone(),
                draft: None,
                background: edit.active.background.clone(),
                keeps_photo: edit.keep_wallpaper,
                expires_in_seconds: 90,
            }),
        )
        .unwrap();
        Preview { edit, pixels, owner }
    })
}
