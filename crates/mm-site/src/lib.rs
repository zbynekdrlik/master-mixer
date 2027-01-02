//! The set-up file of the mixer, written by hand: which strips, devices and
//! outputs there are, and which way the sound goes.
//!
//! It never says how something is set. A level in here would count once and then
//! say something that is not so; levels are in the settings, which the program
//! writes. So unknown keys are refused.
//!
//! What it says about a real hall is site data and stays outside this
//! repository. Circles and the order of the strips are the graph's to judge.

mod check;
mod file;
mod tap;

use std::fmt;

pub use tap::{Place, Tap, TapError};

/// What the mixer consists of.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub name: String,
    /// Samples a second.
    pub rate: u32,
    /// Samples in a block.
    pub block: usize,
    /// In the order in which a surface shows them.
    pub strips: Vec<Strip>,
    pub outputs: Vec<Output>,
    /// The channels of the card, one or two, with the tone by which a watch counts
    /// the breaks in the mixer's sound. It has no level to be set, so that nobody
    /// can turn it down and take the silence for no breaks.
    pub pilot: Option<Vec<u16>>,
    /// Where the chains of plug-ins are computed: the first chain on the first ones
    /// of these processors, the next one on the next, and then from the beginning.
    /// Empty: on any. Chains that are computed at the same time and share their
    /// processors take longer than a block.
    pub processors: Vec<Vec<u32>>,
}

/// An input or a bus: a beginning, a row of devices, and then pan, fader and
/// mute, which every strip has.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    /// What programs call it. It stays when the strip is renamed or moved.
    pub id: String,
    /// What people call it.
    pub name: String,
    pub kind: StripKind,
    pub source: Source,
    /// In the order of the sound.
    pub devices: Vec<Device>,
    /// The address in Ableton Live whose place it takes, as long as a surface
    /// drives both.
    pub replaces: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripKind {
    Input,
    Bus,
}

/// Where the sound of a strip begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// One or two channels of the card, counted from 1.
    Card(Vec<u16>),
    /// A file that is played on command.
    Player,
    /// The sum of other strips.
    Strips(Vec<Tap>),
}

/// A device in a strip.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// What programs call it, within its strip.
    pub id: String,
    pub sort: Sort,
    /// Where its second input takes its sound from.
    pub key: Option<Tap>,
    /// How loud the strip goes on without a plug-in or dfb, when it is late or gone. A
    /// microphone may howl without its filter at the level it has with it.
    pub without_db: f64,
    /// Where a device of ours with a thread of its own is computed. Empty: on any.
    pub processors: Vec<u32>,
    /// The setting of the plug-in, by its title, that is 1 while it is on and 0 while it is
    /// off. The sound goes past it then, and without such a setting it works on.
    pub switch: Option<String>,
    /// The one that is 1 while the strip is muted. The mute is behind the devices, so the
    /// plug-in cannot hear of it.
    pub mute: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sort {
    /// A hosted plug-in, by the name it gives itself.
    Plugin(String),
    Own(Own),
}

/// The devices of ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Own {
    /// A level in the row of the devices, which is no fader.
    Gain,
    Gate,
    Compressor,
    Glue,
    Multiband,
    Limiter,
    /// The filter that keeps a microphone from howling, of the project of this name. Its key
    /// is what the loudspeakers play. It computes in a thread of its own.
    Dfb,
}

impl Own {
    /// Whether it computes beside the sound, so that it can be late.
    #[must_use]
    pub fn is_beside(self) -> bool {
        self == Self::Dfb
    }
}

/// One or two channels of the card that play what is at a place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// Counted from 1.
    pub card: Vec<u16>,
    pub name: String,
    pub from: Tap,
}

/// Why a set-up file is refused: all that is wrong with it, not only the first.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub struct SiteError(Vec<String>);

impl SiteError {
    #[must_use]
    pub fn problems(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Display for SiteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the set-up file is wrong: {}", self.0.join("; "))
    }
}

impl Site {
    /// Reads and checks the text of a set-up file.
    ///
    /// # Errors
    ///
    /// With every problem there is.
    pub fn parse(text: &str) -> Result<Self, SiteError> {
        let file: file::File =
            toml::from_str(text).map_err(|error| SiteError(vec![error.to_string()]))?;
        let (site, mut problems) = file.into_site();
        problems.extend(check::problems(&site));
        if problems.is_empty() {
            Ok(site)
        } else {
            Err(SiteError(problems))
        }
    }

    #[must_use]
    pub fn strip(&self, id: &str) -> Option<&Strip> {
        self.strips.iter().find(|strip| strip.id == id)
    }

    /// How many channels a strip has: those of the card, or two.
    #[must_use]
    pub fn channels(&self, strip: &Strip) -> usize {
        match &strip.source {
            Source::Card(channels) => channels.len(),
            Source::Player | Source::Strips(_) => 2,
        }
    }
}
