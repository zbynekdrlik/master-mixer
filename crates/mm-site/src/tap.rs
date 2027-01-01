//! A named place where sound is taken: `voice@after-mute`.

use std::fmt;
use std::str::FromStr;

/// A place of a strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tap {
    /// The strip's id.
    pub strip: String,
    pub place: Place,
}

/// The places of a strip, in the order of the sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// As it comes in, after the trim.
    In,
    /// Behind the device with this id.
    Behind(String),
    BeforeFader,
    AfterFader,
    AfterMute,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is no place; it is written strip@in, strip@behind device, strip@before-fader, \
     strip@after-fader or strip@after-mute"
)]
pub struct TapError(String);

impl FromStr for Tap {
    type Err = TapError;

    fn from_str(words: &str) -> Result<Self, TapError> {
        let wrong = || TapError(words.to_owned());
        let (strip, place) = words.split_once('@').ok_or_else(wrong)?;
        let place = match place {
            "in" => Place::In,
            "before-fader" => Place::BeforeFader,
            "after-fader" => Place::AfterFader,
            "after-mute" => Place::AfterMute,
            other => match other.strip_prefix("behind ") {
                Some(device) if !device.is_empty() => Place::Behind(device.to_owned()),
                _ => return Err(wrong()),
            },
        };
        if strip.is_empty() {
            return Err(wrong());
        }
        Ok(Self {
            strip: strip.to_owned(),
            place,
        })
    }
}

impl fmt::Display for Tap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.strip, self.place)
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::In => f.write_str("in"),
            Self::Behind(device) => write!(f, "behind {device}"),
            Self::BeforeFader => f.write_str("before-fader"),
            Self::AfterFader => f.write_str("after-fader"),
            Self::AfterMute => f.write_str("after-mute"),
        }
    }
}

impl serde::Serialize for Tap {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Tap {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let words = String::deserialize(from)?;
        words.parse().map_err(serde::de::Error::custom)
    }
}
