//! What the server says to the sound comes in through its standard input.

use std::io::{Read, Result};

/// It is taken away from there. The libraries of a card's driver ask at their start what
/// the standard input is, and Windows answers that for a pipe only when nobody reads
/// from it just then: so the card would open when the next word comes, or never.
///
/// # Errors
///
/// Fails when Windows does not give it away.
#[cfg(windows)]
#[allow(unsafe_code, reason = "Windows has no other way to change it")]
pub fn input() -> Result<impl Read + Send + 'static> {
    use std::fs::File;
    use std::os::windows::io::{AsHandle, IntoRawHandle};

    use windows_sys::Win32::System::Console::{STD_INPUT_HANDLE, SetStdHandle};

    let input = File::from(std::io::stdin().as_handle().try_clone_to_owned()?);
    let nothing = File::open("NUL")?.into_raw_handle();
    // SAFETY: nobody closes the handle any more, so it is good as long as the process.
    if unsafe { SetStdHandle(STD_INPUT_HANDLE, nothing) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(input)
}

/// Nobody asks for it here.
///
/// # Errors
///
/// None.
#[cfg(not(windows))]
pub fn input() -> Result<impl Read + Send + 'static> {
    Ok(std::io::stdin())
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, unsafe_code, reason = "a test may fail this way")]
mod tests {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_CHAR, GetFileType};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};

    use super::*;

    const NAME: &str = "input::tests::a_library_is_told_at_once_what_the_input_is";
    /// Says to this test that it is the child, and how it reads.
    const READS: &str = "MM_MIXER_TEST_READS";

    /// What a library does at its start, while somebody reads.
    fn asks(mut from: impl Read + Send + 'static) -> Option<u32> {
        std::thread::spawn(move || from.read(&mut [0]));
        std::thread::sleep(Duration::from_millis(500));
        let (told, answer) = mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: both only look at a handle that this process has.
            told.send(unsafe { GetFileType(GetStdHandle(STD_INPUT_HANDLE)) })
        });
        answer.recv_timeout(Duration::from_secs(3)).ok()
    }

    #[test]
    fn a_library_is_told_at_once_what_the_input_is() {
        match std::env::var(READS).as_deref() {
            Ok("as it is") => return assert_eq!(asks(std::io::stdin()), None),
            Ok(_) => return assert_eq!(asks(input().unwrap()), Some(FILE_TYPE_CHAR)),
            Err(_) => {}
        }
        for reads in ["as it is", "taken away"] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", NAME]).env(READS, reads);
            // The pipe stays open and nothing comes.
            let mut child = child.stdin(Stdio::piped()).spawn().unwrap();
            let pipe = child.stdin.take();
            assert!(child.wait().unwrap().success(), "{reads}");
            drop(pipe);
        }
    }
}
