//! The hall's own network, which lies in a folder and may be another one while it plays.

use std::fmt::Display;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime};

use dfb_mic::Network;

/// As dfb calls it.
const NAME: &str = "voice.dfnn";
const LOOKS: Duration = Duration::from_secs(1);

/// When it was written, and how long it is.
type Mark = (SystemTime, u64);

/// `None` when there is no file, and why not when there is one that cannot be used.
type Read = Result<Option<Network>, String>;

struct File {
    path: PathBuf,
    /// What it was when it was read the last time.
    read: Option<Mark>,
    /// And at the last look.
    seen: Option<Mark>,
}

/// Looks at the folder in a thread of its own, as a disk may not answer.
pub struct Networks {
    /// Each time that there is another one, or none any more. What cannot be read now is
    /// told at each look.
    pub coming: Receiver<Read>,
    /// The thread ends with this.
    _end: Sender<()>,
}

impl File {
    fn new(folder: &Path) -> Self {
        Self {
            path: folder.join(NAME),
            read: None,
            seen: None,
        }
    }

    /// What is there now when it is not what was read. It has to be the same at two looks:
    /// one that is being copied grows.
    fn news(&mut self) -> Option<Read> {
        let now = mark(&self.path);
        let is_whole = std::mem::replace(&mut self.seen, now) == now;
        (is_whole && now != self.read).then(|| self.read())
    }

    fn read(&mut self) -> Read {
        let path = self.path.display().to_string();
        let why = |error: &dyn Display| format!("{path}: {error}");
        let now = mark(&self.path);
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                self.read = None;
                return Ok(None);
            }
            // Somebody may have it only for a moment.
            Err(error) => return Err(why(&error)),
        };
        self.read = now;
        let network = Network::load(&bytes).map_err(|error| why(&error))?;
        if !network.hears_return() {
            return Err(why(&"it does not hear the loudspeakers"));
        }
        tracing::info!(file = path, about = %network.about(), "dfb's network");
        Ok(Some(network))
    }
}

/// The network in `folder`, and what comes there from now on.
pub fn open(folder: &Path) -> (Read, Networks) {
    let mut file = File::new(folder);
    let first = file.read();
    let ((to, coming), (end, ends)) = (mpsc::channel(), mpsc::channel());
    std::thread::spawn(move || {
        while ends.recv_timeout(LOOKS) == Err(RecvTimeoutError::Timeout) {
            if let Some(read) = file.news()
                && to.send(read).is_err()
            {
                return;
            }
        }
    });
    (first, Networks { coming, _end: end })
}

fn mark(file: &Path) -> Option<Mark> {
    let about = std::fs::metadata(file).ok()?;
    Some((about.modified().ok()?, about.len()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use super::*;

    /// dfb's own for its tests.
    const OTHER: &[u8] = include_bytes!("../tests/data/other.dfnn");

    #[test]
    fn what_comes_into_the_folder_is_told_once_when_it_is_whole() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(NAME);
        let write = |bytes: &[u8]| std::fs::write(&path, bytes).unwrap();
        let mut file = File::new(folder.path());
        assert!(file.read().unwrap().is_none());
        assert!(file.news().is_none() && file.news().is_none());
        write(b"it is");
        assert!(file.news().is_none());
        write(b"it is being copied");
        assert!(file.news().is_none());
        let why = file.news().unwrap().err().unwrap();
        assert!(why.starts_with(&format!("{}: ", path.display())), "{why}");
        assert!(file.news().is_none());
        write(OTHER);
        assert!(file.news().is_none());
        assert!(file.news().unwrap().unwrap().is_some());
        assert!(file.news().is_none());
        // The one that is there at the start is known.
        let mut file = File::new(folder.path());
        assert!(file.read().unwrap().is_some());
        assert!(file.news().is_none() && file.news().is_none());
        std::fs::remove_file(&path).unwrap();
        assert!(file.news().is_none());
        assert!(file.news().unwrap().unwrap().is_none());
        assert!(file.news().is_none());
    }

    #[test]
    fn what_cannot_be_read_now_is_tried_again() {
        let folder = tempfile::tempdir().unwrap();
        // Nobody can read a folder as a file.
        std::fs::create_dir(folder.path().join(NAME)).unwrap();
        let mut file = File::new(folder.path());
        assert!(file.read().is_err());
        assert!(file.news().is_none());
        for _ in 0..2 {
            assert!(file.news().unwrap().is_err());
        }
    }
}
