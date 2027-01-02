//! The hall's own network, which lies in a folder and may be another one while it plays.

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

struct File {
    path: PathBuf,
    /// What it was when it was read the last time.
    used: Option<Mark>,
    /// And at the last look.
    seen: Option<Mark>,
}

/// Looks at the folder in a thread of its own, as a disk may not answer.
pub struct Networks {
    /// Each that comes into the folder, or why it is none.
    pub coming: Receiver<Result<Network, String>>,
    /// The thread ends with this.
    _end: Sender<()>,
}

impl File {
    fn new(folder: &Path) -> Self {
        let path = folder.join(NAME);
        let now = mark(&path);
        Self {
            path,
            used: now,
            seen: now,
        }
    }

    /// Whether it is another one now, which is said once. It has to be the same at two looks:
    /// one that is being copied grows. When it is gone the filters go on with what they have.
    fn is_new(&mut self) -> bool {
        let now = mark(&self.path);
        let is_whole = std::mem::replace(&mut self.seen, now) == now;
        let is_new = is_whole && now.is_some() && now != self.used;
        if is_new {
            self.used = now;
        }
        is_new
    }

    /// `None` when there is no such file.
    fn read(&self) -> Result<Option<Network>, String> {
        let why = |error: &dyn std::fmt::Display| format!("{}: {error}", self.path.display());
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(why(&error)),
        };
        let network = Network::load(&bytes).map_err(|error| why(&error))?;
        if !network.hears_return() {
            return Err(why(&"it does not hear the loudspeakers"));
        }
        tracing::info!(file = %self.path.display(), about = %network.about(), "dfb's network");
        Ok(Some(network))
    }
}

/// The network in `folder`, if there is one or why it cannot be used, and those that come
/// there from now on.
pub fn open(folder: &Path) -> (Result<Option<Network>, String>, Networks) {
    let mut file = File::new(folder);
    let first = file.read();
    let ((to, coming), (end, ends)) = (mpsc::channel(), mpsc::channel());
    std::thread::spawn(move || {
        while ends.recv_timeout(LOOKS) == Err(RecvTimeoutError::Timeout) {
            if file.is_new()
                && let Some(read) = file.read().transpose()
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

    #[test]
    fn another_network_is_told_once_when_it_is_whole() {
        let folder = tempfile::tempdir().unwrap();
        let write = |bytes: &[u8]| std::fs::write(folder.path().join(NAME), bytes).unwrap();
        let mut file = File::new(folder.path());
        assert!(!file.is_new() && !file.is_new());
        write(b"it is");
        assert!(!file.is_new());
        write(b"it is being copied");
        assert!(!file.is_new());
        assert!(file.is_new());
        assert!(!file.is_new());
        // The one that was there at the start is known.
        let mut file = File::new(folder.path());
        assert!(!file.is_new() && !file.is_new());
        std::fs::remove_file(folder.path().join(NAME)).unwrap();
        assert!(!file.is_new() && !file.is_new());
    }

    #[test]
    fn what_is_no_network_is_told() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(NAME);
        let read = || File::new(folder.path()).read();
        assert!(read().unwrap().is_none());
        std::fs::write(&path, b"it is none").unwrap();
        let why = read().err().unwrap();
        assert!(why.starts_with(&format!("{}: ", path.display())), "{why}");
        // dfb's own for its tests.
        std::fs::write(&path, include_bytes!("../tests/data/other.dfnn")).unwrap();
        assert!(read().unwrap().is_some());
    }
}
