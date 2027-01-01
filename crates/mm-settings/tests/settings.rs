//! Which settings fit a set-up file, and how they are written.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::collections::BTreeMap;

use astack_dynamics::{CompressorSettings, GateSettings};
use mm_settings::{Change, DeviceSettings, PluginState, Settings, StripSettings, Values, What};
use mm_site::Site;

fn site() -> Site {
    Site::parse(
        r#"
        name = "One voice"
        rate = 96000
        block = 128
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [
          { id = "eq", plugin = "Pro-Q 4", without_db = 0 },
          { id = "gate", own = "gate" },
          { id = "comp", own = "compressor" },
          { id = "level", own = "gain" },
        ]
        "#,
    )
    .unwrap()
}

fn voice() -> StripSettings {
    let gate = GateSettings {
        threshold_db: -40.0,
        return_db: 0.0,
        attack_ms: 3.0,
        hold_ms: 60.0,
        release_ms: 150.0,
        floor_db: -8.0,
        look_ahead_ms: 0.0,
        flip: false,
        keyed: false,
    };
    let compressor = CompressorSettings {
        threshold_db: -18.0,
        ratio: f64::INFINITY,
        attack_ms: 1.0,
        release_ms: 120.0,
        knee_db: 0.5,
        gain_db: 0.0,
        look_ahead_ms: 0.0,
    };
    let values = [
        ("eq", Values::Plugin(PluginState(vec![0, 1, 254]))),
        ("gate", Values::Gate(gate)),
        ("comp", Values::Compressor(compressor)),
        ("level", Values::GainDb(-6.0)),
    ];
    StripSettings {
        trim_db: 5.0,
        pan: 0.0,
        fader_db: Some(-4.5),
        muted: false,
        devices: values
            .into_iter()
            .map(|(id, values)| (id.to_owned(), DeviceSettings { on: true, values }))
            .collect(),
    }
}

fn settings(voice: StripSettings) -> Settings {
    Settings {
        strips: BTreeMap::from([("voice".to_owned(), voice)]),
    }
}

/// The problems of the voice after this was done to it.
fn problems(change: impl FnOnce(&mut StripSettings)) -> Vec<String> {
    let mut voice = voice();
    change(&mut voice);
    settings(voice).problems(&site())
}

#[test]
fn what_is_written_is_read_back() {
    let mut voice = voice();
    voice.fader_db = None;
    let settings = settings(voice);
    let text = serde_json::to_string(&settings).unwrap();
    assert!(text.contains(r#""plugin":"AAH+""#), "{text}");
    assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), settings);
}

/// Settings are in files, and an update can go back to the version before. When this text
/// changes, that one does not read what the newer one wrote, and the hall sounds as it did
/// before the update. So it changes only for a reason.
#[test]
fn the_files_are_as_0_3_0_writes_them() {
    let compressor = serde_json::json!({
        "threshold_db": -18.0, "ratio": null, "attack_ms": 1.0, "release_ms": 120.0,
        "knee_db": 0.5, "gain_db": 0.0, "look_ahead_ms": 0.0,
    });
    let gate = serde_json::json!({
        "threshold_db": -40.0, "return_db": 0.0, "attack_ms": 3.0, "hold_ms": 60.0,
        "release_ms": 150.0, "floor_db": -8.0, "look_ahead_ms": 0.0, "flip": false,
        "keyed": false,
    });
    let file = serde_json::json!({"strips": {"voice": {
        "trim_db": 5.0, "pan": 0.0, "fader_db": -4.5, "muted": false, "devices": {
            "comp": {"on": true, "values": {"compressor": compressor}},
            "eq": {"on": true, "values": {"plugin": "AAH+"}},
            "gate": {"on": true, "values": {"gate": gate}},
            "level": {"on": true, "values": {"gain-db": -6.0}},
        },
    }}});
    let settings = settings(voice());
    for device in settings.strips["voice"].devices.values() {
        match device.values {
            // A new one is a change of the files too.
            Values::GainDb(_) | Values::Gate(_) | Values::Compressor(_) | Values::Plugin(_) => {}
        }
    }
    assert_eq!(serde_json::to_value(&settings).unwrap(), file);
    assert_eq!(serde_json::from_value::<Settings>(file).unwrap(), settings);
}

#[test]
fn a_state_shows_its_size_and_not_its_bytes() {
    let state = Values::Plugin(PluginState(vec![1; 2424]));
    assert_eq!(format!("{state:?}"), "Plugin(PluginState(2424 bytes))");
}

#[test]
fn settings_that_fit_have_no_problems() {
    assert_eq!(problems(|_| ()), [""; 0]);
    // The ends of the ranges are in them.
    assert_eq!(
        problems(|voice| {
            voice.trim_db = -35.0;
            voice.pan = -1.0;
            voice.fader_db = Some(6.0);
        }),
        [""; 0]
    );
    assert_eq!(problems(|voice| voice.fader_db = None), [""; 0]);
}

#[test]
fn what_is_out_of_range_is_told() {
    let told = problems(|voice| {
        voice.trim_db = 35.1;
        voice.pan = 1.5;
        voice.fader_db = Some(6.1);
    });
    assert_eq!(
        told,
        [
            "strip voice: a trim of 35.1 dB",
            "strip voice: a pan of 1.5",
            "strip voice: a fader at 6.1 dB"
        ]
    );
    assert_eq!(
        problems(|voice| voice.fader_db = Some(f64::NEG_INFINITY)),
        ["strip voice: a fader at -inf dB"]
    );
    assert_eq!(problems(|voice| voice.trim_db = f64::NAN).len(), 1);
}

#[test]
fn a_plug_in_without_a_state_is_told() {
    let told = problems(|voice| {
        let eq = voice.devices.get_mut("eq").unwrap();
        eq.values = Values::Plugin(PluginState(Vec::new()));
    });
    assert_eq!(told, ["strip voice, device eq: a plug-in without a state"]);
}

#[test]
fn a_gate_that_goes_by_a_key_needs_one() {
    let keyed = |voice: &mut StripSettings| {
        let Values::Gate(gate) = &mut voice.devices.get_mut("gate").unwrap().values else {
            panic!("a gate")
        };
        gate.keyed = true;
    };
    assert_eq!(
        problems(keyed),
        ["strip voice, device gate: it goes by a key, and has none"]
    );
    let mut site = site();
    site.strips[0].devices[1].key = Some("voice@in".parse().unwrap());
    let mut voice = voice();
    keyed(&mut voice);
    assert_eq!(settings(voice).problems(&site), [""; 0]);
}

#[test]
fn a_device_out_of_range_is_told_with_its_name() {
    let told = problems(|voice| {
        for (id, device) in &mut voice.devices {
            match &mut device.values {
                Values::Gate(gate) => gate.attack_ms = 0.0,
                Values::Compressor(compressor) => compressor.ratio = 0.5,
                Values::GainDb(db) => *db = -36.0,
                Values::Plugin(_) => assert_eq!(id, "eq"),
            }
        }
    });
    assert_eq!(told.len(), 3, "{told:?}");
    // By their names, as what is beyond is told without a set-up file.
    assert!(told[0].starts_with("strip voice, device comp: a ratio"));
    assert!(told[1].starts_with("strip voice, device gate: an attack"));
    assert_eq!(told[2], "strip voice, device level: a gain of -36 dB");
}

#[test]
fn what_is_missing_or_too_much_is_told() {
    assert_eq!(
        Settings::default().problems(&site()),
        ["strip voice is not set"]
    );
    let mut more = settings(voice());
    more.strips.insert("old".to_owned(), voice());
    assert_eq!(
        more.problems(&site()),
        ["strip old is set, and there is none"]
    );
    let told = problems(|voice| {
        let eq = voice.devices.remove("eq").unwrap();
        voice.devices.insert("old".to_owned(), eq);
    });
    assert_eq!(
        told,
        [
            "strip voice, device eq is not set",
            "strip voice, device old is set, and there is none"
        ]
    );
}

#[test]
fn settings_of_another_sort_of_device_are_told() {
    let told = problems(|voice| {
        let level = voice.devices["level"].clone();
        voice.devices.insert("gate".to_owned(), level);
    });
    assert_eq!(
        told,
        ["strip voice, device gate: these are the settings of something else"]
    );
}

fn change(what: What) -> Change {
    let strip = "voice".to_owned();
    Change { strip, what }
}

#[test]
fn changes_are_made_in_their_order() {
    let mut set = settings(voice());
    let level = DeviceSettings {
        on: false,
        values: Values::GainDb(3.0),
    };
    let changes = [
        change(What::TrimDb(1.0)),
        change(What::Pan(-0.5)),
        change(What::FaderDb(Some(-20.0))),
        change(What::Muted(true)),
        change(What::Device {
            id: "level".to_owned(),
            set: level.clone(),
        }),
        change(What::FaderDb(None)),
    ];
    // They go from one program to the other as text.
    let text = serde_json::to_string(&changes).unwrap();
    let changes: Vec<Change> = serde_json::from_str(&text).unwrap();
    set.change(&site(), &changes).unwrap();
    let mut wanted = voice();
    (wanted.trim_db, wanted.pan, wanted.fader_db, wanted.muted) = (1.0, -0.5, None, true);
    wanted.devices.insert("level".to_owned(), level);
    assert_eq!(set, settings(wanted));
}

#[test]
fn of_changes_that_cannot_be_none_is_made() {
    let before = settings(voice());
    let other = Change {
        strip: "nobody".to_owned(),
        what: What::Pan(0.0),
    };
    let device = |id: &str| {
        change(What::Device {
            id: id.to_owned(),
            set: before.strips["voice"].devices["gate"].clone(),
        })
    };
    for (wrong, why) in [
        (other, "there is no strip nobody"),
        (device("none"), "strip voice has no device none"),
        (
            device("comp"),
            "strip voice, device comp: these are the settings of something else",
        ),
        (change(What::Pan(1.5)), "strip voice: a pan of 1.5"),
    ] {
        let mut set = before.clone();
        let told = set.change(&site(), &[change(What::Muted(true)), wrong]);
        assert_eq!(told, Err(vec![why.to_owned()]));
        assert_eq!(set, before);
    }
}
