//! The mixer itself: what the set-up file says there is ([`mm_site`]), set as the
//! settings say ([`mm_settings`]), made of the parts of astack.
//!
//! It is the same one for the hall and for files. Who plays it has the card or the
//! files, and the plug-ins: this crate says which chains of them it needs
//! ([`Plan::chains`]) and gets each one's half with the sound back
//! ([`Plan::build`]). So it starts no process, as the program with the card must
//! not.

#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

mod level;
mod listen;
mod mixer;
mod pilot;
mod plan;
mod row;

pub use level::Level;
pub use listen::{LOUDNESS, Listeners, SOUNDS};
pub use mixer::{Channel, Controls, Mixer, Sound};
pub use pilot::Pilot;
pub use plan::{Plan, PlanError};
pub use row::{Chain, Filter, Hosted};
