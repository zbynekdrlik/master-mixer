//! What the values of Live's own devices mean. A value is either taken over, or
//! has to be as it does nothing, or is known to do nothing. All else is refused,
//! also a value that a later Live adds.

use std::collections::{BTreeMap, BTreeSet};

use astack_dynamics::{CompressorSettings, GateSettings};

/// Values of the second input's way, which is read elsewhere when it is in use.
const SECOND_INPUT: &str = "SideChain/RoutedInput/";

/// Reads the values of one device and remembers which.
struct Values<'a> {
    values: &'a BTreeMap<String, String>,
    known: BTreeSet<&'static str>,
    problems: Vec<String>,
}

impl<'a> Values<'a> {
    fn new(values: &'a BTreeMap<String, String>) -> Self {
        Self {
            values,
            known: BTreeSet::new(),
            problems: Vec::new(),
        }
    }

    fn text(&mut self, name: &'static str) -> &'a str {
        self.known.insert(name);
        self.values.get(name).map_or("missing", String::as_str)
    }

    fn number(&mut self, name: &'static str) -> f64 {
        let text = self.text(name);
        match text.parse::<f64>() {
            Ok(number) if number.is_finite() => number,
            _ => {
                self.problems.push(format!("{name} is {text}"));
                0.0
            }
        }
    }

    /// A value that has to be this one, as any other one would do something
    /// that is not taken over.
    fn only(&mut self, name: &'static str, allowed: &[&str]) {
        let text = self.text(name);
        if !allowed.contains(&text) {
            self.problems.push(format!(
                "{name} is {text}, and only {} is taken over",
                allowed.join(" or ")
            ));
        }
    }

    /// Values that do nothing as the others are.
    fn nothing(&mut self, names: &[&'static str]) {
        self.known.extend(names);
    }

    fn done<T>(mut self, found: T) -> Result<T, String> {
        for (name, value) in self.values {
            if !self.known.contains(name.as_str()) && !name.starts_with(SECOND_INPUT) {
                self.problems
                    .push(format!("{name} is {value}, and it is not known"));
            }
        }
        if self.problems.is_empty() {
            Ok(found)
        } else {
            Err(self.problems.join(", "))
        }
    }
}

fn decibels(factor: f64) -> f64 {
    20.0 * factor.log10()
}

/// What a Utility changes the level by, as a factor. In a strip of one channel
/// it may take the left side only, which is all there is.
pub fn utility(values: &BTreeMap<String, String>, mono: bool) -> Result<f64, String> {
    let mut values = Values::new(values);
    let gain = values.number("Gain");
    values.only("ChannelMode", if mono { &["0", "1"] } else { &["1"] });
    for name in ["PhaseInvertL", "PhaseInvertR", "Mono", "BassMono"] {
        values.only(name, &["false"]);
    }
    for name in ["Mute", "DcFilter", "LegacyMode"] {
        values.only(name, &["false"]);
    }
    values.only("Balance", &["0"]);
    values.only("StereoWidth", &["1"]);
    values.only("MidSideBalance", &["1"]);
    values.nothing(&[
        "BassMonoAudition",
        "BassMonoFrequency",
        "LegacyGain",
        "MidSideBalanceOn",
    ]);
    values.done(gain)
}

pub fn gate(values: &BTreeMap<String, String>) -> Result<GateSettings, String> {
    let mut values = Values::new(values);
    let gate = GateSettings {
        threshold_db: decibels(values.number("Threshold")),
        return_db: values.number("Return"),
        attack_ms: values.number("Attack"),
        hold_ms: values.number("Hold"),
        release_ms: values.number("Release"),
        floor_db: values.number("Gain"),
        look_ahead_ms: 0.0,
        flip: false,
        keyed: false,
    };
    values.only("LookAhead", &["0"]);
    values.only("FlipMode", &["0"]);
    for name in ["SideChain/OnOff", "SideChainEq/On"] {
        values.only(name, &["false"]);
    }
    for name in ["SideListen", "Live8LegacyMode"] {
        values.only(name, &["false"]);
    }
    values.nothing(&[
        "SideChain/DryWet",
        "SideChainEq/Freq",
        "SideChainEq/Gain",
        "SideChainEq/Mode",
        "SideChainEq/Q",
    ]);
    values.done(gate)
}

pub fn compressor(values: &BTreeMap<String, String>) -> Result<CompressorSettings, String> {
    let mut values = Values::new(values);
    let compressor = CompressorSettings {
        threshold_db: decibels(values.number("Threshold")),
        ratio: values.number("Ratio"),
        attack_ms: values.number("Attack"),
        release_ms: values.number("Release"),
        knee_db: values.number("Knee"),
        gain_db: values.number("Gain"),
        look_ahead_ms: 0.0,
    };
    // 0 is the peak mode, the one that the shared compressor follows.
    values.only("Model", &["0"]);
    values.only("LegacyModel", &["1"]);
    values.only("LegacyEnvFollowerMode", &["0"]);
    values.only("LookAhead", &["0"]);
    values.only("DryWet", &["1"]);
    values.only("LogEnvelope", &["true"]);
    for name in ["AutoReleaseControlOnOff", "GainCompensation", "SideListen"] {
        values.only(name, &["false"]);
    }
    for name in ["Live8LegacyMode", "SideChain/OnOff", "SideChainEq_On"] {
        values.only(name, &["false"]);
    }
    values.nothing(&[
        "CrossfaderSmoothingTime",
        "ExpansionRatio",
        "IsOutputCurveVisible",
        "ReleaseTimeLong",
        "ReleaseTimeShort",
        "RmsTimeLong",
        "RmsTimeShort",
        "SideChain/DryWet",
        "SideChainEq_Freq",
        "SideChainEq_Gain",
        "SideChainEq_Mode",
        "SideChainEq_Q",
        "ViewMode",
    ]);
    values.done(compressor)
}
