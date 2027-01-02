//! How the mixer is set: what somebody moves, and nothing of what there is. That
//! is in the set-up file ([`mm_site`]), and every strip and device has the same
//! name here as there.
//!
//! The program writes them. What they say about a real hall is site data.

mod change;
mod knob;
mod state;

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use astack_dynamics::{
    CompressorSettings, GateSettings, GlueSettings, MultibandSettings, SumLimiterSettings,
};
use mm_site::{Own, Site, Sort, Strip};
use serde::{Deserialize, Serialize};

pub use change::{Change, What};
pub use knob::Knob;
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
    Glue(GlueSettings),
    Limiter(SumLimiterSettings),
    /// Much larger than the others.
    Multiband(Box<MultibandSettings>),
    Dfb(DfbSettings),
    Plugin(PluginState),
}

/// The filter on a microphone. What it is switched by is the device's own switch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DfbSettings {
    /// What comes back sooner than this after it was played does not come from the
    /// loudspeakers but from the stage, and stays.
    pub pa_after_ms: f64,
    /// The microphone is turned down in front of a loudspeaker.
    pub quieter_there: bool,
}

/// How late the loudspeakers can be heard at a microphone at the soonest.
pub const PA_AFTER_MS: RangeInclusive<f64> = 0.0..=40.0;

/// Where a fader can stand, as in Live. Below it is silence.
pub const FADER_DB: RangeInclusive<f64> = -70.0..=6.0;
/// How far a trim goes, and a gain.
pub const TRIM_DB: RangeInclusive<f64> = -35.0..=35.0;

impl Settings {
    /// What this version never takes, whatever is in the set-up file: a value out of its
    /// range, or a plug-in without a state.
    #[must_use]
    pub fn beyond(&self) -> Vec<String> {
        let strips = self.strips.iter();
        strips.flat_map(|(id, strip)| strip.beyond(id)).collect()
    }

    /// What keeps these from being the settings of `site`: what is [`beyond`](Self::beyond),
    /// and something that is not set, or is set and not there.
    #[must_use]
    pub fn problems(&self, site: &Site) -> Vec<String> {
        let mut problems = self.beyond();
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
    fn beyond(&self, id: &str) -> Vec<String> {
        let who = format!("strip {id}");
        let mut problems = Vec::new();
        if !TRIM_DB.contains(&self.trim_db) {
            problems.push(format!("{who}: a trim of {} dB", self.trim_db));
        }
        if !(-1.0..=1.0).contains(&self.pan) {
            problems.push(format!("{who}: a pan of {}", self.pan));
        }
        if let Some(db) = self.fader_db
            && !FADER_DB.contains(&db)
        {
            problems.push(format!("{who}: a fader at {db} dB"));
        }
        for (device, settings) in &self.devices {
            let problem = settings.values.beyond();
            problems.extend(problem.map(|problem| format!("{who}, device {device}: {problem}")));
        }
        problems
    }

    fn problems(&self, strip: &Strip) -> Vec<String> {
        let who = format!("strip {}", strip.id);
        let mut problems = Vec::new();
        for device in &strip.devices {
            let who = format!("{who}, device {}", device.id);
            match self.devices.get(&device.id) {
                Some(settings) if !settings.values.are_of(&device.sort) => {
                    problems.push(format!("{who}: these are the settings of something else"));
                }
                Some(settings) => {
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
    fn beyond(&self) -> Option<String> {
        match self {
            Self::GainDb(db) => (!TRIM_DB.contains(db)).then(|| format!("a gain of {db} dB")),
            Self::Gate(gate) => gate.check().err().map(|error| error.to_string()),
            Self::Compressor(compressor) => compressor.check().err().map(|error| error.to_string()),
            Self::Glue(glue) => glue.check().err().map(|error| error.to_string()),
            Self::Limiter(limiter) => limiter.check().err().map(|error| error.to_string()),
            Self::Multiband(bands) => bands.check().err().map(|error| error.to_string()),
            Self::Dfb(DfbSettings { pa_after_ms, .. }) => (!PA_AFTER_MS.contains(pa_after_ms))
                .then(|| format!("loudspeakers that are heard after {pa_after_ms} ms")),
            // It would begin as it came from the shop.
            Self::Plugin(state) => {
                (state.0.is_empty()).then(|| "a plug-in without a state".to_owned())
            }
        }
    }

    fn are_of(&self, sort: &Sort) -> bool {
        matches!(
            (self, sort),
            (Self::GainDb(_), Sort::Own(Own::Gain))
                | (Self::Gate(_), Sort::Own(Own::Gate))
                | (Self::Compressor(_), Sort::Own(Own::Compressor))
                | (Self::Glue(_), Sort::Own(Own::Glue))
                | (Self::Limiter(_), Sort::Own(Own::Limiter))
                | (Self::Multiband(_), Sort::Own(Own::Multiband))
                | (Self::Dfb(_), Sort::Own(Own::Dfb))
                | (Self::Plugin(_), Sort::Plugin(_))
        )
    }
}
