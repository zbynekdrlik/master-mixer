//! What is another thing on Windows, as it is everywhere else.

use std::io::{Read, Result};
use std::process::Command;

/// What the server says to the sound comes in through its standard input.
///
/// # Errors
///
/// None.
pub fn input() -> Result<impl Read + Send + 'static> {
    Ok(std::io::stdin())
}

/// Whoever ends the server from its console does not end it: it ends with its input, and
/// releases the driver of the card.
pub(crate) fn alone(command: &mut Command) {
    std::os::unix::process::CommandExt::process_group(command, 0);
}

/// Listens from now on for somebody who ends this program or closes the console that it
/// runs in, and waits for that. It has to be called in a runtime of tokio.
///
/// # Errors
///
/// Fails when the computer does not tell that.
pub fn told_to_end() -> Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};

    let (mut ends, mut breaks, mut closes) = (
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
        signal(SignalKind::hangup())?,
    );
    Ok(async move {
        tokio::select! {
            _ = ends.recv() => {}
            _ = breaks.recv() => {}
            _ = closes.recv() => {}
        }
    })
}
