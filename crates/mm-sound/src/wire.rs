//! What the server and the sound say to each other. Both are one file, so there are
//! no versions.

use astack_host::Door;
use mm_settings::{Change, Settings};
use serde::{Deserialize, Serialize};

/// The first one is a start, and there is no other.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToSound {
    Start(Box<Start>),
    /// All of them in the same block. The settings took them already.
    Change(Vec<Change>),
}

/// What to play.
#[derive(Debug, Serialize, Deserialize)]
pub struct Start {
    /// The set-up file, as it is written.
    pub set_up: String,
    pub settings: Settings,
    /// Of each chain of plug-ins, in the order of the plan's.
    pub doors: Vec<Door>,
    pub card: Card,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Card {
    /// The name of its ASIO driver.
    Asio(String),
    /// None: a clock calls for the sound and nobody hears it. Each input hears this
    /// value all the time.
    Clock { hears: f32 },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FromSound {
    /// Of each strip in the order of the set-up file, the highest level behind its
    /// mute since the last time, left and right, as an amplitude.
    Levels(Vec<[f32; 2]>),
    /// Whenever it changed, once a second at most.
    Now(Now),
}

/// How it stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Now {
    /// The card calls for sound.
    pub plays: bool,
    /// Why it does not.
    pub because: Option<String>,
    /// Blocks that the card called for more than a block too late, since it was
    /// opened.
    pub late: u64,
    /// How often the card said that a block came too late, since it was opened.
    pub overloads: u64,
    /// How often the card was closed and opened again.
    pub resets: u64,
    /// What made sound that is none, and in how many blocks.
    pub broken: Vec<(String, u64)>,
}
