//! How the mixer is set: what somebody moves, and nothing of what there is. That
//! is in the set-up file ([`mm_site`]), and every strip and device has the same
//! name here as there.
//!
//! The program writes them. What they say about a real hall is site data.

mod change;
mod state;

use std::collections::BTreeMap;

use astack_dynamics::{CompressorSettings, GateSettings};
use mm_site::{Own, Site, Sort, Strip};
use serde::{Deserialize, Serialize};

pub use change::{Change, What};
pub use state::PluginState;

/// How everything is set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// By the strip's id.
    pub strips: BTreeMap<String, StripSettings>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StripSettings {
    /// What the sound is changed by as it comes in.
    pub trim_db: f64,
    /// From -1, left, to 1, right.
    pub pan: f64,
    /// `None` is silence.
    pub fader_db: Option<f64>,
    pub muted: bool,
    /// By the device's id.
    pub devices: BTreeMap<String, DeviceSettings>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceSettings {
    pub on: bool,
    pub values: Values,
}

/// What is set in a device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Values {
    GainDb(f64),
    Gate(GateSettings),
    Compressor(CompressorSettings),
    Plugin(PluginState),
}

/// The most that a fader gives.
const FADER_TOP_DB: f64 = 6.0;
/// How far a gain goes, up and down, in dB.
const GAIN_DB: f64 = 35.0;

impl Settings {
    /// What keeps these from being the settings of `site`: something that is not
    /// set, is set and not there, or is out of its range.
    #[must_use]
    pub fn problems(&self, site: &Site) -> Vec<String> {
        let mut problems = Vec::new();
        for strip in &site.strips {
            match self.strips.get(&strip.id) {
                Some(settings) => problems.extend(settings.problems(strip)),
                None => problems.push(format!("strip {} is not set", strip.id)),
            }
        }
        let gone = self.strips.keys().filter(|id| site.strip(id).is_none());
        problems.extend(gone.map(|id| format!("strip {id} is set, and there is none")));
        problems
    }
}

impl StripSettings {
    fn problems(&self, strip: &Strip) -> Vec<String> {
        let who = format!("strip {}", strip.id);
        let mut problems = Vec::new();
        if !within(self.trim_db, GAIN_DB) {
            problems.push(format!("{who}: a trim of {} dB", self.trim_db));
        }
        if !within(self.pan, 1.0) {
            problems.push(format!("{who}: a pan of {}", self.pan));
        }
        if let Some(db) = self.fader_db
            && !(db.is_finite() && db <= FADER_TOP_DB)
        {
            problems.push(format!("{who}: a fader at {db} dB"));
        }
        for device in &strip.devices {
            let who = format!("{who}, device {}", device.id);
            match self.devices.get(&device.id) {
                Some(settings) => {
                    let problem = settings.values.problem(&device.sort);
                    problems.extend(problem.map(|problem| format!("{who}: {problem}")));
                    if let (Values::Gate(gate), None) = (&settings.values, &device.key)
                        && gate.keyed
                    {
                        problems.push(format!("{who}: it goes by a key, and has none"));
                    }
                }
                None => problems.push(format!("{who} is not set")),
            }
        }
        for id in self.devices.keys() {
            if !strip.devices.iter().any(|device| device.id == *id) {
                problems.push(format!("{who}, device {id} is set, and there is none"));
            }
        }
        problems
    }
}

impl Values {
    fn problem(&self, sort: &Sort) -> Option<String> {
        match (self, sort) {
            (Self::GainDb(db), Sort::Own(Own::Gain)) => {
                (!within(*db, GAIN_DB)).then(|| format!("a gain of {db} dB"))
            }
            (Self::Gate(gate), Sort::Own(Own::Gate)) => {
                gate.check().err().map(|error| error.to_string())
            }
            (Self::Compressor(compressor), Sort::Own(Own::Compressor)) => {
                compressor.check().err().map(|error| error.to_string())
            }
            // It would begin as it came from the shop.
            (Self::Plugin(state), Sort::Plugin(_)) => state
                .0
                .is_empty()
                .then(|| "a plug-in without a state".to_owned()),
            _ => Some("these are the settings of something else".to_owned()),
        }
    }
}

/// Whether a value is a number that is no further from nothing than `most`.
fn within(value: f64, most: f64) -> bool {
    value.abs() <= most
}
