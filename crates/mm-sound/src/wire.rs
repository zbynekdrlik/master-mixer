//! What the server and the sound say to each other. Both are one file, so there are
//! no versions.

use std::path::PathBuf;

use astack_host::Door;
use mm_settings::{Change, Settings};
use mm_site::Tap;
use serde::{Deserialize, Serialize};

/// The first one is a start, and there is no other.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToSound {
    Start(Box<Start>),
    /// All of them in the same block. The settings took them already.
    Change(Vec<Change>),
    /// The sound of these places is wanted, and of no other.
    Listen(Vec<Wanted>),
    /// A fader goes from one level to another in this time, evenly in dB, from when this
    /// comes on. The next change of it ends that.
    Fade {
        strip: String,
        from: f64,
        to: f64,
        ms: u32,
    },
    /// This strip plays what is fed to it from now on. Each playing has a number.
    Play {
        strip: String,
        play: u64,
    },
    /// The next of it, left and right in turn, ahead of when it is heard.
    Feed {
        strip: String,
        #[serde(with = "samples")]
        samples: Vec<f32>,
    },
    /// It is quiet.
    Stop {
        strip: String,
    },
}

/// What to play.
#[derive(Debug, Serialize, Deserialize)]
pub struct Start {
    /// The set-up file, as it is written.
    pub set_up: String,
    pub settings: Settings,
    /// Of each chain of plug-ins, in the order of the plan's.
    pub doors: Vec<Door>,
    /// The folder in which the hall's own network for dfb may lie.
    pub network: PathBuf,
    pub card: Card,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Card {
    /// The name of its ASIO driver.
    Asio(String),
    /// None: a clock calls for the sound and nobody hears it. Each input hears a
    /// square wave of 1 kHz that is this high. A card takes its time to open, and so
    /// does this.
    Clock {
        hears: f32,
        #[serde(default)]
        opens_ms: u32,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FromSound {
    /// Of each strip in the order of the set-up file, the highest level behind its
    /// mute since the last time, left and right, as an amplitude.
    Levels(Vec<[f32; 2]>),
    /// At once when it plays or stops, and what it counts once a second at most.
    Now(Now),
    /// How loud it is at each place of [`mm_mix::LOUDNESS`] of the first strip, then
    /// of the next. 5 times a second. None when that is not known: in the first three
    /// seconds, and while nothing is played.
    Loud(Option<Vec<Loud>>),
    /// The sound of a place that is wanted, about 100 times a second.
    Heard(Heard),
    /// How far each strip is that plays, with the levels.
    Playing(Vec<Playhead>),
    /// What dfb does on each strip that has it, once a second.
    Filters {
        all: Vec<Filtered>,
        /// Why the hall's own network of dfb is not the one they have, although it is there.
        unused: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filtered {
    pub strip: String,
    /// Its id there.
    pub device: String,
    /// Its own word: `off`, `waits`, `looks` or `knows`.
    pub does: String,
    /// How much quieter the strip goes out of it.
    pub takes_db: f32,
    /// Why the sound went past it in this second, if only for a block.
    pub past: Option<String>,
    /// The sound goes past it all the time.
    pub is_out: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playhead {
    pub strip: String,
    /// The number of its [`ToSound::Play`].
    pub play: u64,
    /// So many frames of it were heard. None: there was no room for what came, and it
    /// plays no more.
    pub frames: Option<u64>,
}

/// In LUFS, over the last three seconds. None is silence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Loud {
    pub short: Option<f32>,
    /// Of the voice in it.
    pub voice: Option<f32>,
}

/// A place that somebody listens to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub at: Tap,
    /// The number that the surfaces' side gave it: another one whenever it is listened to
    /// again.
    pub wish: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub at: Tap,
    /// That of the [`Wanted`] for which it came.
    pub wish: u64,
    /// The number of its first frame since this place is listened to. One that is
    /// further on than the last ended says how much was lost.
    pub first: u64,
    /// When the frame with the number 0 was, in microseconds since 1970.
    pub began_us: u64,
    /// Left and right in turn.
    #[serde(with = "samples")]
    pub samples: Vec<f32>,
}

/// As numbers they would be five times as long.
mod samples {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use serde::de::Error as _;
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(samples: &[f32], to: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        to.serialize_str(&BASE64_STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<f32>, D::Error> {
        let bytes = BASE64_STANDARD.decode(String::deserialize(from)?);
        let bytes = bytes.map_err(D::Error::custom)?;
        let (samples, rest) = bytes.as_chunks();
        if rest.is_empty() {
            return Ok(samples.iter().copied().map(f32::from_le_bytes).collect());
        }
        Err(D::Error::custom("a sample has four bytes"))
    }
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
    /// How long the block took that took longest, since the start, in microseconds.
    pub longest_us: u64,
    /// What made sound that is none, and in how many blocks.
    pub broken: Vec<(String, u64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_go_over_as_they_are() -> Result<(), Box<dyn std::error::Error>> {
        let heard = Heard {
            at: "voice@after-mute".parse()?,
            wish: 2,
            first: 960,
            began_us: 1,
            samples: vec![0.1, -0.5, f32::MIN_POSITIVE, 1.0],
        };
        let line = serde_json::to_string(&heard)?;
        assert!(line.contains(r#""at":"voice@after-mute""#), "{line}");
        assert_eq!(serde_json::from_str::<Heard>(&line)?, heard);
        let half = line.replace("\"samples\":\"", "\"samples\":\"AAAA");
        let error = serde_json::from_str::<Heard>(&half).unwrap_err();
        assert!(
            error.to_string().starts_with("a sample has four bytes"),
            "{error}"
        );
        Ok(())
    }
}
