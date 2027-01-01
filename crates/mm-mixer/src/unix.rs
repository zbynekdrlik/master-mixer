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

/// Waits until somebody ends this program.
///
/// # Errors
///
/// Fails when the computer does not tell that.
pub async fn told_to_end() -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let (mut ends, mut breaks) = (
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
    );
    tokio::select! {
        _ = ends.recv() => {}
        _ = breaks.recv() => {}
    }
    Ok(())
}
