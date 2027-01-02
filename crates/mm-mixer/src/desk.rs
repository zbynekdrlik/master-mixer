//! Between this mixer and what surfaces say: the set-up file as a list of strips, the
//! settings as its state, and a write as a change.

use mm_mix::{LOUDNESS, SOUNDS};
use mm_settings::{Change, DeviceSettings, FADER_DB, Settings, StripSettings, TRIM_DB, What};
use mm_site::{Own, Place, Site, Sort, Source, Strip, StripKind};
use mm_sound::Loud;
use wstack_mixer::serve::No;
use wstack_mixer::{
    Can, Device, DeviceNow, DeviceState, Kind, Level, Loudness, Muting, Now, Range, Reason,
    Setting, Takes, Value, Write,
};

/// How much quieter a microphone goes out of dfb. Told by the sound, and nobody can set it.
pub const TAKES: &str = "takes_db";

/// What there is, for surfaces. The `settings` are those of this `site`.
pub fn strips(site: &Site, settings: &Settings) -> Vec<wstack_mixer::Strip> {
    let device = |strip: &Strip, of: &mm_site::Device| {
        let strip = settings.strips.get(&strip.id);
        device(of, strip.and_then(|strip| strip.devices.get(&of.id)))
    };
    let all = site.strips.iter().map(|strip| wstack_mixer::Strip {
        id: strip.id.clone(),
        kind: match strip.kind {
            StripKind::Input => Kind::Input,
            StripKind::Bus => Kind::Bus,
        },
        name: strip.name.clone(),
        channels: 2,
        replaces: strip.replaces.iter().cloned().collect(),
        can: Can {
            fader: Some(Range::new(*FADER_DB.start(), *FADER_DB.end())),
            mute: Some(Muting {}),
            trim: Some(Range::new(*TRIM_DB.start(), *TRIM_DB.end())),
            pan: Some(Range::new(-1.0, 1.0)),
            play: (strip.source == Source::Player).then(|| Takes {
                rates: vec![site.rate],
                channels: 2,
            }),
        },
        into: into(site, strip),
        meter_at: Some("after the mute".into()),
        loudness: LOUDNESS.iter().map(Place::to_string).collect(),
        sound: SOUNDS.iter().map(place).collect(),
        devices: strip.devices.iter().map(|of| device(strip, of)).collect(),
    });
    all.collect()
}

/// Where a strip can be heard. In a chain there is nothing to be had.
fn place(place: &Place) -> wstack_mixer::Place {
    let name = match place {
        Place::In => "As it comes in",
        Place::Behind(device) => device,
        Place::BeforeFader => "Before the fader",
        Place::AfterFader => "After the fader",
        Place::AfterMute => "After the mute",
    };
    wstack_mixer::Place {
        id: place.to_string(),
        name: name.to_owned(),
        // Every chain is done within its block.
        late_ms: 0.0,
    }
}

/// The ids of those that hear it.
fn into(site: &Site, strip: &Strip) -> Vec<String> {
    let hears = |other: &&Strip| match &other.source {
        Source::Strips(taps) => taps.iter().any(|tap| tap.strip == strip.id),
        Source::Card(_) | Source::Player => false,
    };
    let all = site.strips.iter().filter(hears);
    all.map(|other| other.id.clone()).collect()
}

fn device(device: &mm_site::Device, settings: Option<&DeviceSettings>) -> Device {
    let name = match &device.sort {
        Sort::Own(Own::Gain) => "Gain",
        Sort::Own(Own::Gate) => "Gate",
        Sort::Own(Own::Compressor) => "Compressor",
        Sort::Own(Own::Glue) => "Glue compressor",
        Sort::Own(Own::Multiband) => "Multiband compressor",
        Sort::Own(Own::Limiter) => "Limiter",
        // Whoever has a key for it finds it by this, as in Live.
        Sort::Own(Own::Dfb) => "dfb",
        Sort::Plugin(name) => name,
    };
    let knobs = settings.map(|settings| settings.values.knobs());
    let values = knobs.into_iter().flatten().map(|knob| Setting {
        id: knob.id,
        name: knob.name,
        unit: knob.unit.to_owned(),
        min: Some(*knob.range.start()),
        max: Some(*knob.range.end()),
        writable: true,
    });
    let is_dfb = device.sort == Sort::Own(Own::Dfb);
    let takes = is_dfb.then(|| Setting {
        id: TAKES.to_owned(),
        name: "Takes away".to_owned(),
        unit: "dB".to_owned(),
        min: None,
        max: None,
        writable: false,
    });
    Device {
        id: device.id.clone(),
        name: name.to_owned(),
        values: values.chain(takes).collect(),
        ..Device::default()
    }
}

/// How a strip stands when nobody has moved anything yet.
pub fn now(settings: &StripSettings) -> Now {
    let devices = settings.devices.iter().map(|(id, device)| {
        let knobs = device.values.knobs().into_iter();
        let now = DeviceNow {
            on: Value::is(device.on),
            state: DeviceState::Runs,
            values: knobs.map(|knob| (knob.id, Value::is(knob.is))).collect(),
            does: None,
        };
        (id.clone(), now)
    });
    Now {
        fader: Some(Value::is(level(settings.fader_db))),
        mute: Some(Value::is(settings.muted)),
        trim: Some(Value::is(settings.trim_db)),
        pan: Some(Value::is(settings.pan)),
        devices: devices.collect(),
        ramp: None,
        play: None,
    }
}

pub fn level(fader_db: Option<f64>) -> Level {
    fader_db.map_or(Level::Down, Level::Db)
}

pub fn fader_db(level: Level) -> Option<f64> {
    match level {
        Level::Db(db) => Some(db),
        Level::Down => None,
    }
}

/// What the writes of a step change. A device comes once, with all that is set in it.
pub fn changes(settings: &Settings, writes: &[Write]) -> Result<Vec<Change>, No> {
    use wstack_mixer::What as Wanted;

    let mut all = Vec::new();
    for Write { strip, what } in writes {
        let what = match what {
            Wanted::Fader(level) => What::FaderDb(fader_db(*level)),
            Wanted::Mute(is_muted) => What::Muted(*is_muted),
            Wanted::Trim(db) => What::TrimDb(*db),
            Wanted::Pan(pan) => What::Pan(*pan),
            Wanted::Device { device, on } => {
                set(settings, &mut all, strip, device)?.on = *on;
                continue;
            }
            Wanted::Setting { device, value, to } => {
                let set = set(settings, &mut all, strip, device)?;
                if !set.values.turn(value, *to) {
                    return Err(cannot("the device has no such value"));
                }
                continue;
            }
        };
        let strip = strip.clone();
        all.push(Change { strip, what });
    }
    Ok(all)
}

/// How a device is to be set: as it is already among the changes, which it is from now on.
fn set<'a>(
    settings: &Settings,
    all: &'a mut Vec<Change>,
    of: &str,
    device: &str,
) -> Result<&'a mut DeviceSettings, No> {
    let is_it = |change: &Change| {
        let What::Device { id, .. } = &change.what else {
            return false;
        };
        change.strip == of && id == device
    };
    let place = match all.iter().position(is_it) {
        Some(place) => place,
        None => {
            let strip = settings.strips.get(of);
            let set = strip.and_then(|strip| strip.devices.get(device));
            let set = set.ok_or_else(|| cannot("it is not there"))?.clone();
            let (strip, id) = (of.to_owned(), device.to_owned());
            let what = What::Device { id, set };
            all.push(Change { strip, what });
            all.len() - 1
        }
    };
    match all.get_mut(place).map(|change| &mut change.what) {
        Some(What::Device { set, .. }) => Ok(set),
        _ => Err(cannot("it is not there")),
    }
}

fn cannot(why: &str) -> No {
    No {
        code: Reason::Cannot,
        message: why.to_owned(),
    }
}

/// Of every strip. Silence has no end downwards, and what is not known is no number.
pub fn loudness(loud: Option<Vec<Loud>>, strips: usize) -> Vec<Loudness> {
    let known = |loud: Loud| Loudness {
        short: loud.short.unwrap_or(f32::NEG_INFINITY),
        voice: loud.voice.unwrap_or(f32::NEG_INFINITY),
    };
    let unknown = || {
        let place = Loudness {
            short: f32::NAN,
            voice: f32::NAN,
        };
        vec![place; strips * LOUDNESS.len()]
    };
    loud.map_or_else(unknown, |loud| loud.into_iter().map(known).collect())
}

/// As surfaces want it: in dB of full scale, one strip after the other.
pub fn peaks(levels: &[[f32; 2]]) -> Vec<f32> {
    levels
        .iter()
        .flatten()
        .map(|level| 20.0 * level.log10())
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use super::*;

    #[test]
    fn surfaces_hear_of_each_strip_what_it_is_and_what_it_can() {
        let site = Site::parse(
            r#"
            name = "Test"
            rate = 96000
            block = 128

            [[strip]]
            id = "voice"
            name = "Voice"
            kind = "input"
            card = [1]
            replaces = "tracks 1"
            devices = [{ id = "gate", own = "gate" }, { id = "eq", plugin = "Eq", without_db = 0 }]

            [[strip]]
            id = "hall"
            name = "Hall"
            kind = "bus"
            strips = ["voice@after-mute"]
            "#,
        );
        let place = |id: &str, name: &str| wstack_mixer::Place {
            id: id.into(),
            name: name.into(),
            late_ms: 0.0,
        };
        let device = |id: &str, name: &str| Device {
            id: id.into(),
            name: name.into(),
            ..Device::default()
        };
        let strip = |id: &str, name: &str, kind| wstack_mixer::Strip {
            id: id.into(),
            kind,
            name: name.into(),
            channels: 2,
            replaces: Vec::new(),
            can: Can {
                fader: Some(Range::new(-70.0, 6.0)),
                mute: Some(Muting {}),
                trim: Some(Range::new(-35.0, 35.0)),
                pan: Some(Range::new(-1.0, 1.0)),
                play: None,
            },
            into: Vec::new(),
            meter_at: Some("after the mute".into()),
            loudness: vec!["before-fader".into(), "after-mute".into()],
            sound: vec![
                place("in", "As it comes in"),
                place("before-fader", "Before the fader"),
                place("after-fader", "After the fader"),
                place("after-mute", "After the mute"),
            ],
            devices: Vec::new(),
        };
        let gate = r#"{"on": true, "values": {"gate": {"threshold_db": -40, "attack_ms": 3,
            "hold_ms": 60, "release_ms": 150, "floor_db": -8}}}"#;
        let settings = StripSettings {
            trim_db: 0.0,
            pan: 0.0,
            fader_db: None,
            muted: false,
            devices: [("gate".into(), serde_json::from_str(gate).unwrap())].into(),
        };
        let values = now(&settings).devices["gate"].values.clone();
        assert_eq!(values["floor_db"], Value::is(-8.0));
        let settings = Settings {
            strips: [("voice".into(), settings)].into(),
        };
        let mut gate = device("gate", "Gate");
        let setting = |(id, name, unit, min, max): (&str, &str, &str, f64, f64)| Setting {
            id: id.into(),
            name: name.into(),
            unit: unit.into(),
            min: Some(min),
            max: Some(max),
            writable: true,
        };
        gate.values = [
            ("threshold_db", "Threshold", "dB", -100.0, 6.0),
            ("return_db", "Return", "dB", 0.0, 24.0),
            ("attack_ms", "Attack", "ms", 0.01, 1000.0),
            ("hold_ms", "Hold", "ms", 0.0, 1000.0),
            ("release_ms", "Release", "ms", 0.01, 1000.0),
            ("floor_db", "Floor", "dB", -120.0, 0.0),
        ]
        .map(setting)
        .into();
        assert!(values.keys().eq([
            "attack_ms",
            "floor_db",
            "hold_ms",
            "release_ms",
            "return_db",
            "threshold_db"
        ]));
        let voice = wstack_mixer::Strip {
            replaces: vec!["tracks 1".into()],
            into: vec!["hall".into()],
            devices: vec![gate, device("eq", "Eq")],
            ..strip("voice", "Voice", Kind::Input)
        };
        let hall = strip("hall", "Hall", Kind::Bus);
        assert_eq!(strips(&site.unwrap(), &settings), [voice, hall]);
    }

    /// fohmixer finds it by its name, and reads how much it takes away.
    #[test]
    fn dfb_has_a_value_that_nobody_sets() {
        let dfb = mm_site::Device {
            id: "voice-dfb".into(),
            sort: Sort::Own(Own::Dfb),
            key: None,
            without_db: -12.0,
            switch: None,
            mute: None,
            processors: Vec::new(),
        };
        let values =
            r#"{"on": true, "values": {"dfb": {"pa_after_ms": 5, "quieter_there": true}}}"#;
        let told = device(&dfb, Some(&serde_json::from_str(values).unwrap()));
        assert_eq!((&*told.id, &*told.name), ("voice-dfb", "dfb"));
        let values = told.values.iter().map(|of| (&*of.id, of.writable));
        let wanted = [
            ("pa_after_ms", true),
            ("quieter_there", true),
            ("takes_db", false),
        ];
        assert!(values.eq(wanted), "{:?}", told.values);
    }

    #[test]
    fn each_device_of_a_step_is_changed_once() {
        let device = |db: f64| DeviceSettings {
            on: true,
            values: mm_settings::Values::GainDb(db),
        };
        let strip = StripSettings {
            trim_db: 0.0,
            pan: 0.0,
            fader_db: None,
            muted: false,
            devices: ["x", "y"].map(|id| (id.to_owned(), device(0.0))).into(),
        };
        let settings = Settings {
            strips: ["a", "b"].map(|id| (id.to_owned(), strip.clone())).into(),
        };
        let write = |strip: &str, device: &str, to: Option<f64>| {
            let (strip, device) = (strip.to_owned(), device.to_owned());
            let what = match to {
                Some(to) => wstack_mixer::What::Setting {
                    device,
                    value: "gain_db".into(),
                    to,
                },
                None => wstack_mixer::What::Device { device, on: false },
            };
            Write { strip, what }
        };
        let writes = [
            write("a", "x", Some(1.0)),
            write("a", "y", Some(2.0)),
            write("b", "x", Some(3.0)),
            write("a", "x", None),
        ];
        let change = |strip: &str, id: &str, set| Change {
            strip: strip.into(),
            what: What::Device { id: id.into(), set },
        };
        let off = DeviceSettings {
            on: false,
            ..device(1.0)
        };
        let wanted = vec![
            change("a", "x", off),
            change("a", "y", device(2.0)),
            change("b", "x", device(3.0)),
        ];
        assert_eq!(changes(&settings, &writes).ok(), Some(wanted));
        assert!(changes(&settings, &[write("a", "z", None)]).is_err());
    }

    #[test]
    fn a_strip_stands_as_its_settings_say() {
        let settings = StripSettings {
            trim_db: 3.0,
            pan: -0.5,
            fader_db: None,
            muted: true,
            devices: Default::default(),
        };
        let wanted = Now {
            fader: Some(Value::is(Level::Down)),
            mute: Some(Value::is(true)),
            trim: Some(Value::is(3.0)),
            pan: Some(Value::is(-0.5)),
            ..Now::default()
        };
        assert_eq!(now(&settings), wanted);
    }

    #[test]
    fn silence_has_no_end_downwards() {
        let silence = f32::NEG_INFINITY;
        let told = peaks(&[[1.0, 0.1], [0.0, 10.0]]);
        let wanted = [0.0, -20.0, silence, 20.0];
        let close = |(a, b): (&f32, &f32)| a == b || (a - b).abs() < 1e-5;
        assert!(
            told.len() == 4 && told.iter().zip(&wanted).all(close),
            "{told:?}"
        );
        let loud = [(Some(-20.0), None), (None, Some(-30.0))];
        let loud = loud.map(|(short, voice)| Loud { short, voice });
        let told = loudness(Some(loud.into()), 1);
        let told: Vec<_> = told.iter().map(|loud| (loud.short, loud.voice)).collect();
        assert_eq!(told, [(-20.0, silence), (silence, -30.0)]);
        // Nobody may take for silence what is not known.
        let unknown = loudness(None, 3);
        let is_unknown = |loud: &Loudness| loud.short.is_nan() && loud.voice.is_nan();
        assert!(unknown.len() == 6 && unknown.iter().all(is_unknown));
    }
}
