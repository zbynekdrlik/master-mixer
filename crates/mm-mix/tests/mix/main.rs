//! Small mixers out of both files, with stand-ins for the plug-ins.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

mod chains;
mod filters;
mod sound;

use std::time::Instant;

use astack_core::Beside;
use astack_dynamics::{
    BandSettings, CompressorSettings, GateSettings, GlueAttack, GlueRelease, GlueSettings,
    MultibandSettings, SumLimiterSettings,
};
use mm_mix::{Mixer, Plan, PlanError};
use mm_settings::{DeviceSettings, DfbSettings, PluginState, Settings, StripSettings, Values};
use mm_site::{Own, Site, Sort, Tap};

const BLOCK: usize = 128;

/// A hall with these strips and outputs.
fn hall(rest: &str) -> Site {
    Site::parse(&format!(
        "name = \"Test\"\nrate = 96000\nblock = {BLOCK}\n{rest}"
    ))
    .unwrap()
}

/// Everything at 0 dB and heard, and every device on: a level of 0 dB, a gate
/// that lowers what is below -20 dB by 40, a compressor that halves the decibels
/// above -20, the others that do nothing, and plug-ins whose state is the device's id.
fn plain(site: &Site) -> Settings {
    let values = |sort: &Sort, id: &str| match sort {
        Sort::Plugin(_) => Values::Plugin(PluginState(id.as_bytes().to_vec())),
        Sort::Own(Own::Gain) => Values::GainDb(0.0),
        Sort::Own(Own::Gate) => Values::Gate(GateSettings {
            threshold_db: -20.0,
            return_db: 0.0,
            attack_ms: 1.0,
            hold_ms: 1.0,
            release_ms: 1.0,
            floor_db: -40.0,
            look_ahead_ms: 0.0,
            flip: false,
            keyed: false,
        }),
        Sort::Own(Own::Compressor) => Values::Compressor(CompressorSettings {
            threshold_db: -20.0,
            ratio: 2.0,
            attack_ms: 1.0,
            release_ms: 1.0,
            knee_db: 0.0,
            gain_db: 0.0,
            look_ahead_ms: 0.0,
        }),
        Sort::Own(Own::Glue) => Values::Glue(GlueSettings {
            threshold_db: 0.0,
            attack: GlueAttack::Ms1,
            release: GlueRelease::Ms600,
            gain_db: 0.0,
            soft_clip: false,
        }),
        Sort::Own(Own::Multiband) => {
            let band = BandSettings {
                input_db: 0.0,
                above_db: 0.0,
                above_ratio: 0.0,
                below_db: -80.0,
                below_ratio: 0.0,
                attack_ms: 1.0,
                release_ms: 1.0,
                gain_db: 0.0,
            };
            Values::Multiband(Box::new(MultibandSettings {
                low_hz: 200.0,
                high_hz: 2500.0,
                low: band,
                mid: band,
                high: band,
                gain_db: 0.0,
            }))
        }
        Sort::Own(Own::Limiter) => Values::Limiter(SumLimiterSettings {
            gain_db: 0.0,
            ceiling_db: 0.0,
        }),
        Sort::Own(Own::Dfb) => Values::Dfb(DfbSettings {
            pa_after_ms: 5.0,
            quieter_there: false,
        }),
    };
    let strips = site.strips.iter().map(|strip| {
        let devices = strip.devices.iter().map(|device| {
            let values = values(&device.sort, &device.id);
            (device.id.clone(), DeviceSettings { on: true, values })
        });
        let settings = StripSettings {
            trim_db: 0.0,
            pan: 0.0,
            fader_db: Some(0.0),
            muted: false,
            devices: devices.collect(),
        };
        (strip.id.clone(), settings)
    });
    Settings {
        strips: strips.collect(),
    }
}

fn device<'a>(settings: &'a mut Settings, strip: &str, device: &str) -> &'a mut DeviceSettings {
    let strip = settings.strips.get_mut(strip).unwrap();
    strip.devices.get_mut(device).unwrap()
}

/// Stands in for plug-ins: the sound so many times as loud, without its key.
struct Stand {
    times: f64,
    sound: [Vec<f64>; 2],
}

impl Stand {
    fn new(times: f64) -> Self {
        Self {
            times,
            sound: [vec![0.0; BLOCK], vec![0.0; BLOCK]],
        }
    }
}

impl Beside for Stand {
    fn latency(&self) -> usize {
        0
    }

    fn hand(&mut self, sound: [&[f64]; 2], key: [&[f64]; 2]) {
        for ((to, from), key) in self.sound.iter_mut().zip(sound).zip(key) {
            to.clear();
            let key = key.iter().copied().chain(std::iter::repeat(0.0));
            to.extend(
                from.iter()
                    .zip(key)
                    .map(|(from, key)| from * self.times - key),
            );
        }
    }

    fn take(&mut self, heard: [&mut [f64]; 2], _until: Instant) {
        for (to, from) in heard.into_iter().zip(&self.sound) {
            to.copy_from_slice(&from[..to.len()]);
        }
    }

    fn restart(&mut self) {}
}

fn mixer(site: &Site, settings: &Settings, also: &[Tap], times: &[f64]) -> Mixer {
    let hosted = times.iter().map(|times| Stand::new(*times)).collect();
    Plan::new(site, settings, also)
        .unwrap()
        .build(hosted, Vec::<Stand>::new())
        .unwrap()
}

/// Plays `blocks` blocks in which both sides of these strips have these values.
fn play(mixer: &mut Mixer, from: u64, blocks: u64, inputs: &[(&str, [f64; 2])]) {
    for block in from..from + blocks {
        for (name, values) in inputs {
            let strip = mixer.controls.strip(name).unwrap();
            for (to, value) in mixer
                .sound
                .engine
                .input(strip, BLOCK)
                .into_iter()
                .zip(values)
            {
                to.fill(*value);
            }
        }
        let start = block * BLOCK as u64;
        mixer.sound.engine.process(start, BLOCK, &[Instant::now()]);
    }
}

/// The last sample of each channel of the card.
fn heard(mixer: &Mixer) -> Vec<(u16, f64)> {
    let last = |channel: &mm_mix::Channel| {
        let mut sound = [0.0; BLOCK];
        channel.read(&mixer.sound.engine, &mut sound);
        (channel.card, sound[BLOCK - 1])
    };
    mixer.sound.channels.iter().map(last).collect()
}

/// Long enough for every ramp and every device to rest.
const REST: u64 = 400;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn what_cannot_be_made_is_refused() {
    let site = hall(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [{ id = "eq", plugin = "Pro", without_db = 0 }]
        "#,
    );
    let settings = plain(&site);
    let error = Plan::new(&site, &Settings::default(), &[]).err().unwrap();
    assert_eq!(
        error.to_string(),
        "the settings are not those of this set-up file: strip voice is not set"
    );
    for place in ["nobody@in", "voice@behind nothing"] {
        let also = [place.parse().unwrap()];
        let error = Plan::new(&site, &settings, &also).err().unwrap();
        assert_eq!(error.to_string(), format!("there is no {place}"));
    }
    let plan = Plan::new(&site, &settings, &[]).unwrap();
    let none = Vec::<Stand>::new;
    let error = plan.build(none(), none()).err().unwrap();
    assert_eq!(
        error,
        PlanError::Chains {
            given: 0,
            needed: 1
        }
    );
    let plan = Plan::new(&site, &settings, &[]).unwrap();
    let error = plan.build(vec![Stand::new(1.0)], vec![Stand::new(1.0)]);
    assert_eq!(
        error.err().unwrap(),
        PlanError::Filters {
            given: 1,
            needed: 0
        }
    );
}

#[test]
fn a_circle_is_refused() {
    let site = hall(
        r#"
        [[strip]]
        id = "one"
        name = "One"
        kind = "bus"
        strips = ["two@after-mute"]

        [[strip]]
        id = "two"
        name = "Two"
        kind = "bus"
        strips = ["one@after-mute"]
        "#,
    );
    let settings = plain(&site);
    let plan = Plan::new(&site, &settings, &[]).unwrap();
    let none = Vec::<Stand>::new;
    let error = plan.build(none(), none()).err().unwrap();
    assert!(matches!(error, PlanError::Layout(_)), "{error}");
}
