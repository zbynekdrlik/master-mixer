//! The process with the card: it plays the mixer and does nothing else.
//!
//! The server starts it, says by [`Start`] what to play, and gives it every change.
//! It answers with levels and with how it stands. Both go as lines of JSON over the
//! pipes of the child, so nobody else can speak in, and when the server is gone the
//! input ends and it ends too: the plug-ins are the server's.
//!
//! It starts no process. The driver of a card may take that badly.

#[cfg(test)]
mod by_hand;
mod card;
mod clock;
mod ears;
mod fades;
mod hall;
mod players;
mod run;
mod takes;
mod watched;
mod wire;

pub use run::{SoundError, run};
pub use wire::{Card, Filtered, FromSound, Heard, Loud, Now, Playhead, Start, ToSound, Wanted};
