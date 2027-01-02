//! How the mixer is, as it says it itself, and in the words for people.
//!
//! Its page and its icon are programs of their own, the page one in a browser, so there is nothing
//! else in here.

pub mod because;
pub mod words;

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use wstack_state::{Api, Code, Never, State};

/// The path of the door that the page follows the state through. That of surfaces is another
/// one and needs a key; this one may be read by everybody in the network and takes nothing.
pub const DOOR: &str = "/status/api/v1";

/// What goes through the door.
pub enum Seen {}

impl Api for Seen {
    const NAME: &'static str = "the mixer's state";
    type State = Now;
    type Command = Never;
    type Warning = Never;
    type Code = Why;
    type Told = Never;
    type Ask = Never;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Now {
    pub rev: u64,
    pub status: Status,
}

impl State for Now {
    fn rev(&self) -> u64 {
        self.rev
    }
}

/// The door's own reasons: there is no command that could fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    BadRequest,
    ForeignPage,
    NotFound,
    NotSupported,
    Unavailable,
    /// One that this version does not know.
    #[serde(other)]
    Unknown,
}

impl Code for Why {
    const BAD_REQUEST: Self = Self::BadRequest;
    const NOT_SUPPORTED: Self = Self::NotSupported;
    const UNAVAILABLE: Self = Self::Unavailable;

    fn status(self) -> u16 {
        500
    }
}

/// How the mixer is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Status {
    pub version: String,
    /// It is switched on.
    pub on: bool,
    /// It is heard.
    pub plays: bool,
    /// Why not: one of [`because`], or what the card says.
    pub because: Option<String>,
    /// The strips with plug-ins or a dfb that are not heard just now, each at the level that
    /// the set-up file has for that. What happened is told with the devices.
    pub passed_by: BTreeSet<String>,
    /// The plug-ins that did not say how they are set when their window was over. What was
    /// turned in it since they said it last is not in the settings.
    pub unasked: BTreeSet<String>,
    /// What plug-ins did not take of their switch or of the strip's mute since they were
    /// loaded, and why: mostly the set-up file has the title of a setting that they do not
    /// have.
    pub unset: BTreeSet<String>,
    /// Why the settings, or whether it is on, are not in their files. After a restart the
    /// hall would sound as it did before.
    pub unsaved: Option<String>,
    /// Why dfb does not have the network that lies in its folder for this hall. It goes on
    /// with the one it had, and after a start with the one that is built in.
    pub unused_network: Option<String>,
    /// What it began with.
    pub settings: Begun,
    /// How often the sound ended by itself and was started again, since the mixer was
    /// started.
    pub crashes: u64,
    /// As the sound told them last, once a second at most, since it was started. None while
    /// there is no sound.
    pub counts: Option<Counts>,
}

/// The settings that were there when the mixer was started. Each version writes a file of
/// its own, as an update may be taken back, and begins with the newest that it can use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Begun {
    /// The name of their file.
    pub file: String,
    /// When that was written.
    pub written: String,
    /// Files that were written later, each with the reason why it cannot be used. So the
    /// hall may sound as it did some time ago.
    pub newer: Option<String>,
    /// The file that this version wrote itself, when it did not write last. What the others
    /// do not know is there and not heard.
    pub own: Option<String>,
}

/// What may have been heard as a click or a gap, and how near it came to one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Counts {
    /// Blocks that the card called for more than a block too late, since it was opened.
    pub late: u64,
    /// How often the card said that a block came too late, since it was opened.
    pub overloads: u64,
    /// How often the card was closed and opened again.
    pub resets: u64,
    /// How long it took to compute the block that took longest, since the start of the
    /// sound, in microseconds. What the card's driver does with a block comes on top, and
    /// together it has to fit into the time that a block plays.
    pub longest_us: u64,
    /// What made sound that is none, and in how many blocks.
    pub broken: BTreeMap<String, u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_has_its_number_and_a_mistake_is_the_server_s() {
        let now = Now {
            rev: 7,
            status: words::tests::plays_well(),
        };
        assert_eq!(now.rev(), 7);
        assert_eq!(Why::Unknown.status(), 500);
    }
}
