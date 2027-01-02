//! What can be turned in the devices of ours while it plays.

use std::ops::RangeInclusive;

use astack_dynamics::BandSettings;

use crate::{TRIM_DB, Values};

/// One value of a device. Its id is the word that it has in the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Knob {
    pub id: String,
    pub name: String,
    pub unit: &'static str,
    /// Within these the device takes it.
    pub range: RangeInclusive<f64>,
    pub is: f64,
}

/// Gets every value with its id, its name, its unit and its range, and may set it.
type Each<'a> = dyn FnMut(&str, &str, &'static str, RangeInclusive<f64>, &mut f64) + 'a;

/// How far astack lets a level be changed behind a compressor.
const GAIN_DB: RangeInclusive<f64> = -36.0..=36.0;
const THRESHOLD_DB: RangeInclusive<f64> = -100.0..=6.0;

impl Values {
    /// All that can be turned. A plug-in has a window for that, and what a device takes only
    /// when the sound begins anew is not among them.
    #[must_use]
    pub fn knobs(&self) -> Vec<Knob> {
        let mut all = Vec::new();
        self.clone().each(&mut |id, name, unit, range, is| {
            all.push(Knob {
                id: id.to_owned(),
                name: name.to_owned(),
                unit,
                range,
                is: *is,
            });
        });
        all
    }

    /// `false` when there is no such value. Whether the device takes it is not looked at.
    pub fn turn(&mut self, id: &str, to: f64) -> bool {
        let mut is_there = false;
        self.each(&mut |its, _, _, _, is| {
            if its == id {
                (*is, is_there) = (to, true);
            }
        });
        is_there
    }

    fn each(&mut self, of: &mut Each<'_>) {
        match self {
            Self::GainDb(db) => of("gain_db", "Gain", "dB", TRIM_DB, db),
            Self::Gate(gate) => {
                of(
                    "threshold_db",
                    "Threshold",
                    "dB",
                    THRESHOLD_DB,
                    &mut gate.threshold_db,
                );
                of("return_db", "Return", "dB", 0.0..=24.0, &mut gate.return_db);
                of(
                    "attack_ms",
                    "Attack",
                    "ms",
                    0.01..=1000.0,
                    &mut gate.attack_ms,
                );
                of("hold_ms", "Hold", "ms", 0.0..=1000.0, &mut gate.hold_ms);
                of(
                    "release_ms",
                    "Release",
                    "ms",
                    0.01..=1000.0,
                    &mut gate.release_ms,
                );
                of("floor_db", "Floor", "dB", -120.0..=0.0, &mut gate.floor_db);
            }
            Self::Compressor(comp) => {
                of(
                    "threshold_db",
                    "Threshold",
                    "dB",
                    THRESHOLD_DB,
                    &mut comp.threshold_db,
                );
                // Without an end it lets nothing over the threshold; 100 to 1 is not heard to
                // do otherwise.
                of("ratio", "Ratio", "", 1.0..=100.0, &mut comp.ratio);
                of(
                    "attack_ms",
                    "Attack",
                    "ms",
                    0.01..=1000.0,
                    &mut comp.attack_ms,
                );
                of(
                    "release_ms",
                    "Release",
                    "ms",
                    0.01..=3000.0,
                    &mut comp.release_ms,
                );
                of("knee_db", "Knee", "dB", 0.0..=24.0, &mut comp.knee_db);
                of("gain_db", "Gain", "dB", GAIN_DB, &mut comp.gain_db);
            }
            Self::Glue(glue) => {
                of(
                    "threshold_db",
                    "Threshold",
                    "dB",
                    -40.0..=0.0,
                    &mut glue.threshold_db,
                );
                of("gain_db", "Gain", "dB", GAIN_DB, &mut glue.gain_db);
            }
            Self::Limiter(limiter) => {
                of("gain_db", "Gain", "dB", GAIN_DB, &mut limiter.gain_db);
                of(
                    "ceiling_db",
                    "Ceiling",
                    "dB",
                    -36.0..=0.0,
                    &mut limiter.ceiling_db,
                );
            }
            Self::Multiband(bands) => {
                // Which of the two is lower the device looks at by itself.
                of(
                    "low_hz",
                    "Low up to",
                    "Hz",
                    20.0..=20_000.0,
                    &mut bands.low_hz,
                );
                of(
                    "high_hz",
                    "High from",
                    "Hz",
                    20.0..=20_000.0,
                    &mut bands.high_hz,
                );
                band("low", "Low", &mut bands.low, of);
                band("mid", "Mid", &mut bands.mid, of);
                band("high", "High", &mut bands.high, of);
                of("gain_db", "Gain", "dB", GAIN_DB, &mut bands.gain_db);
            }
            Self::Plugin(_) => {}
        }
    }
}

fn band(id: &str, name: &str, band: &mut BandSettings, of: &mut Each<'_>) {
    let mut of = |its: &str, what: &str, unit, range, is: &mut f64| {
        of(
            &format!("{id}.{its}"),
            &format!("{name}: {what}"),
            unit,
            range,
            is,
        );
    };
    let (level, gain) = (-80.0..=0.0, -24.0..=24.0);
    let time = 0.1..=3000.0;
    of("input_db", "input", "dB", gain.clone(), &mut band.input_db);
    of(
        "above_db",
        "lowered above",
        "dB",
        level.clone(),
        &mut band.above_db,
    );
    of(
        "above_ratio",
        "lowered by",
        "dB/dB",
        -1.0..=0.0,
        &mut band.above_ratio,
    );
    of("below_db", "raised below", "dB", level, &mut band.below_db);
    of(
        "below_ratio",
        "raised by",
        "dB/dB",
        0.0..=1.0,
        &mut band.below_ratio,
    );
    of(
        "attack_ms",
        "attack",
        "ms",
        time.clone(),
        &mut band.attack_ms,
    );
    of("release_ms", "release", "ms", time, &mut band.release_ms);
    of("gain_db", "gain", "dB", gain, &mut band.gain_db);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use super::*;

    /// One of each sort, as the settings have them.
    fn all() -> Vec<Values> {
        let band = r#"{"above_db": -12, "above_ratio": -0.7, "below_db": -60, "below_ratio": 0,
            "attack_ms": 30, "release_ms": 300}"#;
        let multiband = format!(
            r#"{{"multiband": {{"low_hz": 200, "high_hz": 9000,
                "low": {band}, "mid": {band}, "high": {band}}}}}"#
        );
        let all = [
            r#"{"gain-db": -3}"#,
            r#"{"gate": {"threshold_db": -40, "attack_ms": 3, "hold_ms": 60,
                "release_ms": 150, "floor_db": -8}}"#,
            r#"{"compressor": {"threshold_db": -18, "ratio": 4, "attack_ms": 1,
                "release_ms": 120}}"#,
            r#"{"glue": {"threshold_db": -29, "attack": "30 ms", "release": "auto"}}"#,
            r#"{"limiter": {"ceiling_db": -0.5}}"#,
            &multiband,
        ];
        all.map(|values| serde_json::from_str(values).unwrap())
            .into()
    }

    #[test]
    fn every_value_goes_as_far_as_its_device_takes_it() {
        for values in all() {
            assert_eq!(values.beyond(), None);
            for knob in values.knobs() {
                for to in [*knob.range.start(), *knob.range.end()] {
                    let mut turned = values.clone();
                    assert!(turned.turn(&knob.id, to));
                    let now = turned.knobs();
                    let others = |all: &[Knob]| -> Vec<Knob> {
                        (all.iter().filter(|other| other.id != knob.id).cloned()).collect()
                    };
                    assert_eq!(others(&now), others(&values.knobs()));
                    let is = now.iter().find(|now| now.id == knob.id).unwrap().is;
                    assert_eq!(is, to, "{}", knob.id);
                    // The two ends of the middle band must not change places.
                    let is_past = (knob.id == "low_hz" && to > 9000.0)
                        || (knob.id == "high_hz" && to < 200.0);
                    assert_eq!(turned.beyond().is_some(), is_past, "{} at {to}", knob.id);
                }
                // A little further there is an end, but for the ratio, which goes on.
                for to in [knob.range.start() - 1e-3, knob.range.end() + 1e-3] {
                    let mut turned = values.clone();
                    turned.turn(&knob.id, to);
                    let is_open = knob.id == "ratio" && to > 1.0;
                    assert_eq!(turned.beyond().is_none(), is_open, "{} at {to}", knob.id);
                }
            }
        }
    }

    #[test]
    fn each_value_has_one_name_that_it_has_in_the_settings_too() {
        for values in all() {
            let text = serde_json::to_value(&values).unwrap();
            let sort = text.as_object().unwrap().values().next().unwrap().clone();
            let mut ids: Vec<String> = values.knobs().into_iter().map(|knob| knob.id).collect();
            for (knob, id) in values.knobs().iter().zip(&ids) {
                let path = id.replace('.', "/");
                let is = sort.pointer(&format!("/{path}")).unwrap_or(&sort);
                assert_eq!(is.as_f64(), Some(knob.is), "{id}");
                assert!(!knob.name.is_empty());
            }
            let many = ids.len();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), many);
        }
        let many: Vec<usize> = all().iter().map(|values| values.knobs().len()).collect();
        assert_eq!(many, [1, 6, 6, 2, 2, 27]);
    }

    #[test]
    fn what_is_not_there_is_not_turned() {
        for mut values in all() {
            let before = values.clone();
            assert!(!values.turn("look_ahead_ms", 1.0) && !values.turn("", 1.0));
            assert_eq!(values, before);
        }
        let mut plugin = Values::Plugin(crate::PluginState(b"state".to_vec()));
        assert!(plugin.knobs().is_empty() && !plugin.turn("gain_db", 1.0));
    }
}
