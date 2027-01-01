//! The child with the sound.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use mm_sound::ToSound;

use crate::Setup;
use crate::server::Event;

/// The first argument of this program when it is the sound.
pub const ROLE: &str = "sound";

/// How long it may take to end by itself. A driver that is not closed properly may
/// not open again.
const ENDS: Duration = Duration::from_secs(3);
const LOOKS: u32 = 300;

pub(crate) struct Sound {
    child: Child,
    /// Its input ends with this.
    words: Option<Sender<ToSound>>,
}

impl Sound {
    /// Starts it. What it says comes out of `events` under this number.
    pub fn start(setup: &Setup, number: u64, events: Sender<Event>) -> std::io::Result<Self> {
        let mut command = Command::new(&setup.program);
        command.arg(ROLE);
        if let Some(log) = &setup.log {
            command.arg("--log").arg(log);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn()?;
        let (words, said) = mpsc::channel();
        if let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) {
            // Threads of their own, as one that hangs takes nothing.
            std::thread::spawn(move || write(to, &said));
            std::thread::spawn(move || {
                for line in BufReader::new(from).lines().map_while(Result::ok) {
                    match serde_json::from_str(&line) {
                        Ok(word) => drop(events.send(Event::Said(number, word))),
                        // A driver may print too.
                        Err(_) => tracing::warn!(line, "the sound said something else"),
                    }
                }
                drop(events.send(Event::Ended(number)));
            });
        }
        Ok(Self {
            child,
            words: Some(words),
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn say(&self, word: ToSound) {
        if let Some(words) = &self.words {
            // When it is gone, its end is on its way here.
            let _ = words.send(word);
        }
    }

    /// Ends it, and says how it ended.
    pub fn end(mut self) -> String {
        self.close()
    }

    /// Ends it at once, as one that hangs does not end by itself.
    pub fn kill(mut self) {
        // What went wrong here goes wrong again when it is dropped, and is told then.
        let _ = self.child.kill();
    }

    fn close(&mut self) -> String {
        self.words = None;
        for _ in 0..LOOKS {
            match self.child.try_wait() {
                Ok(Some(status)) => return status.to_string(),
                Ok(None) => std::thread::sleep(ENDS / LOOKS),
                Err(error) => return error.to_string(),
            }
        }
        let killed = self.child.kill().and_then(|()| self.child.wait());
        killed.map_or_else(|error| error.to_string(), |_| "it was killed".to_owned())
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let how = self.close();
        tracing::debug!(how, "the sound ended");
    }
}

fn write(mut to: ChildStdin, words: &Receiver<ToSound>) {
    for word in words {
        let line = match serde_json::to_string(&word) {
            Ok(line) => line,
            Err(error) => {
                tracing::error!(%error, "a word to the sound cannot be written");
                continue;
            }
        };
        if writeln!(to, "{line}").and_then(|()| to.flush()).is_err() {
            return;
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use mm_sound::{Card, FromSound};

    use super::*;

    #[test]
    fn what_a_driver_prints_ends_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("sound");
        // No UTF-8, as of a driver that prints in the letters of its country.
        let says = r#"printf '\363\377\n{"levels":[]}\n'"#;
        std::fs::write(&program, format!("#!/bin/sh\n{says}\ncat > /dev/null\n")).unwrap();
        let may_run = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, may_run).unwrap();
        let setup = Setup {
            program,
            set_up: folder.path().into(),
            settings: folder.path().into(),
            plugins: Vec::new(),
            card: Card::Clock { hears: 0.0 },
            log: None,
        };
        let (events, said) = mpsc::channel();
        let sound = Sound::start(&setup, 7, events).unwrap();
        let next = || said.recv_timeout(Duration::from_secs(20)).unwrap();
        let word = next();
        assert!(matches!(word, Event::Said(7, FromSound::Levels(_))));
        sound.end();
        assert!(matches!(next(), Event::Ended(7)));
    }
}
