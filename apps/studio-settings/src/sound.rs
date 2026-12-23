// SPDX-License-Identifier: MIT
use crowbar_actions::sound::{self, SoundSetArgs, SoundSnapshot};
use crowbar_actions::{ActionError, pw_mon};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) trait AudioBackend: Send + Sync {
    fn fetch(&self) -> Result<SoundSnapshot, ActionError>;
    fn set(&self, args: &SoundSetArgs) -> Result<SoundSnapshot, ActionError>;
    fn spawn_watcher(&self, tx: Sender<SoundSnapshot>);
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemAudioBackend;

impl AudioBackend for SystemAudioBackend {
    fn fetch(&self) -> Result<SoundSnapshot, ActionError> {
        sound::get()
    }

    fn set(&self, args: &SoundSetArgs) -> Result<SoundSnapshot, ActionError> {
        sound::set(args)
    }

    fn spawn_watcher(&self, tx: Sender<SoundSnapshot>) {
        spawn_sound_watcher(tx);
    }
}

fn monitor_command() -> Command {
    let mut command = Command::new(pw_mon::PROGRAM);
    command
        .args(pw_mon::watch_args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Trailing-edge coalescer so a `changed:` volume/mute event arriving after `added:` is never dropped.
fn coalesce_watcher_events<F>(
    ping_rx: Receiver<()>,
    tx: Sender<SoundSnapshot>,
    settle: Duration,
    max_wait: Duration,
    mut fetch: F,
) where
    F: FnMut() -> Result<SoundSnapshot, ActionError>,
{
    let mut last_sent: Option<SoundSnapshot> = None;

    while ping_rx.recv().is_ok() {
        let burst_start = Instant::now();
        loop {
            let remaining_max = max_wait.saturating_sub(burst_start.elapsed());
            if remaining_max.is_zero() {
                break;
            }
            let wait = settle.min(remaining_max);
            match ping_rx.recv_timeout(wait) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Ok(current) = fetch()
            && last_sent.as_ref() != Some(&current)
        {
            last_sent = Some(current.clone());
            if tx.send(current).is_err() {
                break;
            }
        }
    }
}

/// Spawns an event-driven watcher (`pw-mon --no-colors`) that sends updated
/// [`SoundSnapshot`] values only when the parsed audio state actually changes.
/// While audio is idle, `pw-mon` produces no output and the UI receives zero
/// wakeups.
fn spawn_sound_watcher(tx: Sender<SoundSnapshot>) {
    let (ping_tx, ping_rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("crowbar-sound-coalesce".into())
        .spawn(move || {
            coalesce_watcher_events(
                ping_rx,
                tx,
                Duration::from_millis(80),
                Duration::from_millis(250),
                sound::get,
            );
        });

    let _ = thread::Builder::new()
        .name("crowbar-sound-watch".into())
        .spawn(move || {
            let Ok(mut child) = monitor_command().spawn() else {
                return;
            };
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();

            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if pw_mon::names_a_change(&line) && ping_tx.send(()).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    use crowbar_actions::sound::AudioEndpoint;

    fn command_line(command: &Command) -> (String, Vec<String>) {
        (
            command.get_program().to_string_lossy().into_owned(),
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
        )
    }

    #[test]
    fn the_monitor_is_run_from_the_path_with_these_arguments() {
        let command = monitor_command();
        assert_eq!(
            command_line(&command),
            ("pw-mon".to_owned(), vec!["--no-colors".to_owned()])
        );
        assert_eq!(command.get_envs().count(), 0);
        assert_eq!(command.get_current_dir(), None);
    }

    #[test]
    fn watcher_reads_once_per_burst_and_delivers_each_new_level() {
        let (ping_tx, ping_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let burst = |tx: &Sender<()>| {
            tx.send(()).unwrap();
            tx.send(()).unwrap();
        };
        burst(&ping_tx);
        let mut next_burst = Some(ping_tx);
        let mut levels = [65, 65, 42].into_iter();
        coalesce_watcher_events(ping_rx, out_tx, Duration::ZERO, Duration::MAX, || {
            let volume_percent = levels.next().unwrap();
            if levels.len() == 0 {
                next_burst.take();
            } else {
                burst(next_burst.as_ref().unwrap());
            }
            Ok(SoundSnapshot {
                outputs: vec![AudioEndpoint {
                    id: 32,
                    name: "Dummy Output".into(),
                    volume_percent,
                    muted: false,
                    is_default: true,
                }],
                inputs: Vec::new(),
            })
        });
        assert_eq!(levels.len(), 0);
        let received: Vec<_> = out_rx.iter().map(|s| s.outputs[0].volume_percent).collect();
        assert_eq!(received, [65, 42]);
    }
}
