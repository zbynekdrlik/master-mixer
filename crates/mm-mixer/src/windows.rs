//! What is another thing on Windows. No test of a computer with Linux sees this, so the
//! search for changes that no test notices leaves it out.

use std::io::{Read, Result};
use std::process::Command;

/// What the server says to the sound comes in through its standard input. It is taken
/// away from there. The libraries of a card's driver ask at their start what the
/// standard input is. An older Windows, as the hall has one, may answer that for a pipe
/// only when nobody reads from it just then: so the card would open when the next word
/// comes, or never.
///
/// # Errors
///
/// Fails when Windows does not give it away.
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

/// No window opens for it, and whoever ends the server from its console does not end it.
pub(crate) fn alone(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
}

/// Listens from now on for somebody who ends this program by its console, with Ctrl+C or
/// Ctrl+Break, or closes the window of that, and waits for it. It has to be called in a
/// runtime of tokio.
///
/// # Errors
///
/// Fails when Windows does not tell that.
pub fn told_to_end() -> Result<impl Future<Output = ()>> {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};

    let (mut ends, mut breaks, mut closes) = (ctrl_c()?, ctrl_break()?, ctrl_close()?);
    Ok(async move {
        tokio::select! {
            _ = ends.recv() => {}
            _ = breaks.recv() => {}
            _ = closes.recv() => {}
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, unsafe_code, reason = "a test may fail this way")]
mod tests {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_CHAR, GetFileType};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};

    use super::*;

    /// Says to this test that it is the child.
    const IS_CHILD: &str = "MM_MIXER_TEST_IS_CHILD";

    #[test]
    fn a_library_is_told_at_once_what_the_input_is() {
        if std::env::var(IS_CHILD).is_ok() {
            let mut from = input().unwrap();
            std::thread::spawn(move || from.read(&mut [0]));
            std::thread::sleep(Duration::from_millis(500));
            // As a library does at its start.
            let (told, answer) = mpsc::channel();
            std::thread::spawn(move || {
                // SAFETY: both only look at a handle that this process has.
                told.send(unsafe { GetFileType(GetStdHandle(STD_INPUT_HANDLE)) })
            });
            let answer = answer.recv_timeout(Duration::from_secs(3));
            return assert_eq!(answer, Ok(FILE_TYPE_CHAR));
        }
        // As the test is called here, without the name of the crate.
        let (_, module) = module_path!().split_once("::").unwrap();
        let name = format!("{module}::a_library_is_told_at_once_what_the_input_is");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", &name]).env(IS_CHILD, "yes");
        // The pipe stays open and nothing comes.
        let child = child.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = child.spawn().unwrap();
        let pipe = child.stdin.take();
        let ended = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        let is_done = ended.status.success() && said.contains("1 passed");
        assert!(is_done, "{said}");
        drop(pipe);
    }
}
