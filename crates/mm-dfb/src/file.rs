//! Whether there is another network in the folder than the one the filters have.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use dfb_mic::Network;

/// As dfb calls it.
const NAME: &str = "voice.dfnn";

/// When it was written, and how long it is.
type Mark = (SystemTime, u64);

pub struct File {
    pub folder: PathBuf,
    /// What it was when it was read the last time.
    used: Option<Mark>,
    /// And at the last look.
    seen: Option<Mark>,
}

impl File {
    pub fn new(folder: &Path) -> Self {
        let folder = folder.to_owned();
        let now = mark(&folder.join(NAME));
        Self {
            folder,
            used: now,
            seen: now,
        }
    }

    /// Whether it is another one now, which is said once. It has to be the same at two looks:
    /// one that is being copied grows. When it is gone the filters go on with what they have.
    pub fn is_new(&mut self) -> bool {
        let now = mark(&self.folder.join(NAME));
        let is_whole = std::mem::replace(&mut self.seen, now) == now;
        let is_new = is_whole && now.is_some() && now != self.used;
        if is_new {
            self.used = now;
        }
        is_new
    }
}

/// Else dfb would take its own network in place of one that it cannot use, and the filters
/// have a better one already.
pub fn check(folder: &Path) -> Result<(), String> {
    let bytes = std::fs::read(folder.join(NAME)).map_err(|error| error.to_string())?;
    let network = Network::load(&bytes).map_err(|error| error.to_string())?;
    if network.hears_return() {
        Ok(())
    } else {
        Err("it does not hear the loudspeakers".to_owned())
    }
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
    fn what_is_no_network_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        assert!(check(folder.path()).is_err());
        std::fs::write(folder.path().join(NAME), b"it is none").unwrap();
        assert!(check(folder.path()).is_err());
        // dfb's own for its tests.
        let other = include_bytes!("../tests/data/other.dfnn");
        std::fs::write(folder.path().join(NAME), other).unwrap();
        assert_eq!(check(folder.path()), Ok(()));
    }
}
