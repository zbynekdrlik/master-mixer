//! What is read from a small set that was made up for this.

#![allow(clippy::unwrap_used, reason = "a test may fail this way")]

use mm_set::{Device, Kind, Set, SetError};

const SMALL: &str = include_str!("data/small.xml");

fn small() -> Set {
    Set::from_xml(SMALL.as_bytes()).unwrap()
}

fn close(is: f64, should: f64) {
    assert!((is - should).abs() < 1e-3, "{is} instead of {should}");
}

#[test]
fn the_tracks_come_in_their_order_with_ways_and_levels() {
    let set = small();
    assert_eq!(set.creator, "Ableton Live 12.4.16");
    assert_eq!(set.tracks.len(), 2);
    let voice = &set.tracks[0];
    assert_eq!((voice.id, voice.name.as_str()), (11, "Voice & one"));
    assert!(!voice.is_return);
    assert_eq!(voice.input.as_deref(), Some("AudioIn/External/M0"));
    assert_eq!(voice.output.as_deref(), Some("AudioOut/External/M2"));
    close(voice.fader_db.unwrap(), -6.0);
    close(voice.pan, -0.25);
    assert!(!voice.muted);
    assert_eq!(voice.sends_db, [Some(0.0)]);
    assert_eq!(set.sends_before_fader, [true]);
    let sum = &set.tracks[1];
    assert!(sum.is_return && sum.muted);
    assert_eq!(sum.input, None);
}

#[test]
fn an_automation_is_told_as_it_cannot_be_taken_over() {
    let set = small();
    assert!(!set.tracks[0].automated);
    assert!(set.tracks[1].automated);
}

#[test]
fn devices_have_their_values_by_name() {
    let set = small();
    let trim = &set.tracks[0].devices[0];
    assert_eq!((trim.label.as_str(), trim.on), ("Trim", true));
    let Kind::Own { tag, values } = &trim.kind else {
        panic!("{trim:?}")
    };
    assert_eq!(tag, "StereoGain");
    assert_eq!(values.get("Gain").map(String::as_str), Some("1.995262315"));
}

#[test]
fn a_plug_in_keeps_its_state_and_its_second_input() {
    let set = small();
    let device = &set.tracks[0].devices[1];
    let Kind::Plugin(plugin) = &device.kind else {
        panic!("{device:?}")
    };
    assert_eq!(plugin.name, "Made-up EQ");
    assert_eq!(plugin.class_id, "00000001ffffffff00000010000000ff");
    assert_eq!(plugin.state, [0x1a, 0x0b, 0xfc]);
    assert_eq!(
        device.second_input.as_deref(),
        Some("AudioIn/Track.13/PostFxOut")
    );
}

#[test]
fn a_rack_has_its_chains_with_what_is_in_them() {
    let set = small();
    let rack = &set.tracks[0].devices[2];
    let Kind::Rack(chains) = &rack.kind else {
        panic!("{rack:?}")
    };
    assert_eq!(chains.len(), 2);
    assert_eq!((chains[0].name.as_str(), chains[0].on), ("In use", true));
    assert_eq!((chains[1].name.as_str(), chains[1].on), ("Old", false));
    close(chains[0].level_db.unwrap(), 0.0);
    assert_eq!((chains[0].pan, chains[1].pan), (1.0, 0.0));
    // The lowest place of Live's fader is silence and no level.
    assert_eq!(chains[1].level_db, None);
    let gate = &chains[0].devices[0];
    assert!(!gate.on);
    let Kind::Own { tag, values } = &gate.kind else {
        panic!("{gate:?}")
    };
    assert_eq!(tag, "Gate");
    assert_eq!(values.get("Threshold").map(String::as_str), Some("0.1"));
    assert_eq!(
        values.get("Live8LegacyMode").map(String::as_str),
        Some("false")
    );
    // What lies deeper is not lost, and has its way as its name.
    assert_eq!(
        values.get("SideChainEq/Freq").map(String::as_str),
        Some("80")
    );
    assert_eq!(
        values.get("SideChainEq/On").map(String::as_str),
        Some("true")
    );
    let names: Vec<&str> = values.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "Live8LegacyMode",
            "LookAhead",
            "SideChainEq/Freq",
            "SideChainEq/On",
            "Threshold"
        ]
    );
}

#[test]
fn a_second_input_that_is_switched_off_is_none() {
    let on = r#"<SideChain><OnOff><Manual Value="true" />"#;
    assert_eq!(SMALL.matches(on).count(), 1);
    let set = Set::from_xml(SMALL.replace(on, &on.replace("true", "false")).as_bytes()).unwrap();
    assert_eq!(set.tracks[0].devices[1].second_input, None);
    let none = SMALL.replace("AudioIn/Track.13/PostFxOut", "AudioIn/None");
    let set = Set::from_xml(none.as_bytes()).unwrap();
    assert_eq!(set.tracks[0].devices[1].second_input, None);
}

#[test]
fn the_lowest_place_of_a_fader_is_silence() {
    let at = |value: &str| {
        let set = Set::from_xml(SMALL.replace("0.5011872336", value).as_bytes()).unwrap();
        set.tracks[0].fader_db
    };
    assert_eq!(at("0.0003163"), None);
    close(at("0.0003200").unwrap(), -69.897);
}

#[test]
fn what_is_heard_leaves_out_what_is_off() {
    let set = small();
    let heard: Vec<&str> = set.tracks[0].heard().map(Device::what).collect();
    assert_eq!(heard, ["StereoGain", "Made-up EQ"]);
}

#[test]
fn a_gzipped_set_is_the_same() {
    use std::io::Write;
    let mut file = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    file.write_all(SMALL.as_bytes()).unwrap();
    assert_eq!(Set::read(&file.finish().unwrap()).unwrap(), small());
}

#[test]
fn what_is_no_set_is_refused_with_the_reason() {
    assert!(matches!(
        Set::read(b"no gzip"),
        Err(SetError::NotGzipped(_))
    ));
    assert!(matches!(
        Set::from_xml(b"<Song/>"),
        Err(SetError::Missing(_))
    ));
    assert!(matches!(
        Set::from_xml(b"<Ableton><LiveSet>"),
        Err(SetError::Xml(_))
    ));
    for wrong in ["loud", "inf"] {
        let broken = SMALL.replace("0.5011872336", wrong);
        let error = Set::from_xml(broken.as_bytes()).unwrap_err().to_string();
        assert!(
            error.contains(wrong) && error.contains("Voice & one"),
            "{error}"
        );
    }
}
