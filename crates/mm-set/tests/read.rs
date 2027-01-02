//! What is read from a small set that was made up for this.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use mm_set::{Chain, Device, Kind, Monitoring, Set, SetError, to_db};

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
    assert_eq!(voice.output, "AudioOut/External/M2");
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
    let settings = plugin.settings.iter();
    let settings: Vec<_> = settings
        .map(|(is, at)| (is.as_str(), at.as_str()))
        .collect();
    assert_eq!(settings, [("Amount", "1"), ("Width", "0.25")]);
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
    assert_eq!((chains[0].name.as_str(), chains[0].heard), ("In use", true));
    assert_eq!((chains[1].name.as_str(), chains[1].heard), ("Old", false));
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

/// The set after one place of its text was changed.
fn with(from: &str, to: &str) -> Set {
    assert_eq!(SMALL.matches(from).count(), 1, "{from}");
    Set::from_xml(SMALL.replace(from, to).as_bytes()).unwrap()
}

fn chains(set: &Set) -> &[Chain] {
    let Kind::Rack(chains) = &set.tracks[0].devices[2].kind else {
        panic!("no rack")
    };
    chains
}

/// What the first chain and the second one of the rack have before their
/// mixers, made from what is to be there.
fn two_chains(first: &str, second: &str, selector: &str) -> Set {
    let on = SMALL.replace(
        r#"<MixerDevice><Speaker><Manual Value="false" />"#,
        r#"<MixerDevice><Speaker><Manual Value="true" />"#,
    );
    let on = on.replace("0.0003162277571", "1");
    let mut parts = on.split("<MixerDevice>");
    let (one, two, three) = (
        parts.next().unwrap(),
        parts.next().unwrap(),
        parts.next().unwrap(),
    );
    let text = format!("{one}{first}<MixerDevice>{two}{second}<MixerDevice>{three}");
    let selector = format!("<ChainSelector><Manual Value=\"{selector}\" /></ChainSelector>");
    let text = text.replace("</Branches>", &format!("</Branches>{selector}"));
    Set::from_xml(text.as_bytes()).unwrap()
}

fn heard(set: &Set) -> [bool; 2] {
    [chains(set)[0].heard, chains(set)[1].heard]
}

#[test]
fn a_solo_silences_the_chains_beside_it() {
    let (solo, none) = (
        r#"<IsSoloed Value="true" />"#,
        r#"<IsSoloed Value="false" />"#,
    );
    assert_eq!(heard(&two_chains(none, none, "0")), [true, true]);
    assert_eq!(heard(&two_chains(none, solo, "0")), [false, true]);
    assert_eq!(heard(&two_chains(solo, none, "0")), [true, false]);
    assert_eq!(heard(&two_chains(solo, solo, "0")), [true, true]);
}

#[test]
fn the_chain_selector_chooses_who_is_heard() {
    let range = |min: u8, full_from: u8, full_to: u8, max: u8| {
        format!(
            "<BranchSelectorRange><Min Value=\"{min}\" /><Max Value=\"{max}\" />\
             <CrossfadeMin Value=\"{full_from}\" /><CrossfadeMax Value=\"{full_to}\" />\
             </BranchSelectorRange>"
        )
    };
    let (low, high) = (range(0, 0, 10, 10), range(11, 11, 127, 127));
    assert_eq!(heard(&two_chains(&low, &high, "0")), [true, false]);
    assert_eq!(heard(&two_chains(&low, &high, "10")), [true, false]);
    assert_eq!(heard(&two_chains(&low, &high, "11")), [false, true]);
    assert_eq!(heard(&two_chains(&low, &high, "127")), [false, true]);
    // Between silence and its full level it is heard, and how loud is told.
    let fading = range(0, 20, 100, 127);
    for (at, told) in [("19", 1), ("20", 0), ("100", 0), ("101", 1)] {
        let set = two_chains(&fading, &high, at);
        assert!(chains(&set)[0].heard, "{at}");
        assert_eq!(chains(&set)[0].besides.len(), told, "{at}");
    }
    let set = two_chains(&fading, &high, "19");
    assert_eq!(
        chains(&set)[0].besides,
        ["the chain selector at 19 fades it"]
    );
}

#[test]
fn a_chain_at_the_lowest_level_is_not_heard() {
    let set = with(
        r#"<Speaker><Manual Value="true" /></Speaker><Volume><Manual Value="1" /></Volume><Panorama><Manual Value="1" />"#,
        r#"<Speaker><Manual Value="true" /></Speaker><Volume><Manual Value="0.0003" /></Volume><Panorama><Manual Value="1" />"#,
    );
    assert!(!chains(&set)[0].heard);
}

#[test]
fn what_a_macro_moves_is_told() {
    let macro_ = r#"<KeyMidi><Channel Value="16" /><NoteOrController Value="3" /></KeyMidi>"#;
    let midi = macro_.replace("16", "9");
    let gain = r#"<Gain><Manual Value="1.995262315" />"#;
    let set = with(
        gain,
        &format!("<Gain>{macro_}<Manual Value=\"1.995262315\" />"),
    );
    assert_eq!(
        set.tracks[0].devices[0].besides,
        ["Gain is moved by a macro"]
    );
    // A controller moves the value itself.
    let set = with(
        gain,
        &format!("<Gain>{midi}<Manual Value=\"1.995262315\" />"),
    );
    assert_eq!(set.tracks[0].devices[0].besides, [""; 0]);
    let pan = r#"<Panorama><Manual Value="1" />"#;
    let set = with(pan, &format!("<Panorama>{macro_}<Manual Value=\"1\" />"));
    assert_eq!(chains(&set)[0].besides, ["Panorama is moved by a macro"]);
    // Also what lies deeper in a device, and it is told there and not at the rack.
    let freq = r#"<Freq><LomId Value="0" />"#;
    let set = with(freq, &format!("{freq}{macro_}"));
    assert_eq!(
        chains(&set)[0].devices[0].besides,
        ["Freq is moved by a macro"]
    );
    assert_eq!(set.tracks[0].devices[2].besides, [""; 0]);
    let set = with(pan, &format!("<Panorama>{macro_}<Manual Value=\"1\" />"));
    // The macros of the rack are in its chains, and not in the rack itself.
    assert_eq!(set.tracks[0].devices[2].besides, [""; 0]);
}

#[test]
fn what_nothing_is_known_of_is_told() {
    let none = [""; 0];
    let small = small();
    assert_eq!(small.tracks[0].besides, none);
    assert_eq!(small.tracks[1].besides, none);
    assert_eq!(chains(&small)[0].besides, none);
    for device in &small.tracks[0].devices {
        assert_eq!(device.besides, none);
    }
    let speaker = "<Speaker><Manual Value=\"true\" /></Speaker>\n      <Volume>";
    for (put, told) in [
        (r#"<PanMode Value="0" />"#, None),
        (r#"<PanMode Value="1" />"#, Some("PanMode is 1")),
        (r#"<CrossFadeState Value="1" />"#, None),
        (
            r#"<CrossFadeState Value="0" />"#,
            Some("CrossFadeState is 0"),
        ),
        (r#"<On><Manual Value="false" /></On>"#, Some("On is false")),
        (r#"<Newer Value="3" />"#, Some("Newer is 3")),
        ("<Newest />", Some("Newest is there")),
        (r#"<IsFolded Value="true" />"#, None),
    ] {
        let set = with(speaker, &format!("{put}{speaker}"));
        let told: Vec<&str> = told.into_iter().collect();
        assert_eq!(set.tracks[0].besides, told, "{put}");
    }
    let envelopes = "<AutomationEnvelopes><Envelopes /></AutomationEnvelopes>";
    for (put, told) in [
        (r#"<Freeze Value="true" />"#, Some("Freeze is true")),
        (r#"<TrackDelay><Value Value="0" /></TrackDelay>"#, None),
        (
            r#"<TrackDelay><Value Value="1.5" /></TrackDelay>"#,
            Some("TrackDelay is 1.5"),
        ),
    ] {
        let set = with(envelopes, &format!("{envelopes}{put}"));
        let told: Vec<&str> = told.into_iter().collect();
        assert_eq!(set.tracks[0].besides, told, "{put}");
    }
    let set = with(
        "<Branches>",
        r#"<ReturnBranches><AudioEffectBranch /></ReturnBranches><MacroControls.3><Manual Value="5" /></MacroControls.3><Branches>"#,
    );
    assert_eq!(
        set.tracks[0].devices[2].besides,
        ["ReturnBranches is there"]
    );
}

#[test]
fn a_second_input_that_is_changed_on_its_way_is_told() {
    let way = "</Routable></RoutedInput></SideChain>";
    for (put, told) in [
        (
            r#"</Routable><Volume><Manual Value="1" /></Volume></RoutedInput><DryWet><Manual Value="1" /></DryWet></SideChain>"#,
            vec![],
        ),
        (
            r#"</Routable><Volume><Manual Value="0.5" /></Volume></RoutedInput><DryWet><Manual Value="0" /></DryWet></SideChain>"#,
            vec![
                "the level of its second input is 0.5",
                "the mix of its second input is 0",
            ],
        ),
    ] {
        assert_eq!(with(way, put).tracks[0].devices[1].besides, told);
    }
    let set = with(
        way,
        r#"</Routable></RoutedInput><Newer Value="3" /></SideChain>"#,
    );
    assert_eq!(set.tracks[0].devices[1].besides, ["Newer is 3"]);
}

#[test]
fn what_another_device_moves_is_told() {
    let gain = r#"<Gain><Manual Value="1.995262315" />"#;
    let sources = |count: u8| {
        let count = format!("<ModulationSourceCount Value=\"{count}\" />");
        with(gain, &gain.replace("<Gain>", &format!("<Gain>{count}")))
    };
    assert_eq!(sources(0).tracks[0].devices[0].besides, [""; 0]);
    assert_eq!(
        sources(2).tracks[0].devices[0].besides,
        ["ModulationSourceCount of Gain is 2"]
    );
    let set = with("<Tracks>", "<SignalModulations /><Tracks>");
    assert_eq!(set.besides, [""; 0]);
    let set = with(
        "<Tracks>",
        "<SignalModulations><One /></SignalModulations><Tracks>",
    );
    assert_eq!(set.besides, ["SignalModulations is there"]);
}

#[test]
fn a_switch_that_a_macro_moves_counts_as_on() {
    let moved = r#"<KeyMidi><Channel Value="16" /></KeyMidi>"#;
    let gate = r#"<Gate Id="1"><On>"#;
    let set = with(gate, &format!("{gate}{moved}"));
    let gate = &chains(&set)[0].devices[0];
    assert!(gate.on);
    assert_eq!(gate.besides, ["On is moved by a macro"]);
    // The second chain is off and at silence, and each alone keeps it unheard.
    let both = r#"<Speaker><Manual Value="false" /></Speaker><Volume><Manual Value="0.0003162277571" /></Volume>"#;
    let speaker = both.replace("<Speaker>", &format!("<Speaker>{moved}"));
    let volume = both.replace("<Volume>", &format!("<Volume>{moved}"));
    let either = speaker.replace("<Volume>", &format!("<Volume>{moved}"));
    for (put, heard) in [(speaker, false), (volume, false), (either, true)] {
        assert_eq!(chains(&with(both, &put))[1].heard, heard, "{put}");
    }
}

#[test]
fn a_track_says_when_it_lets_its_input_through() {
    assert_eq!(small().tracks[0].monitoring, None);
    let mixer = "<DeviceChain>\n     <AudioInputRouting>";
    for (value, monitoring) in [
        ("0", Monitoring::In),
        ("1", Monitoring::Auto),
        ("2", Monitoring::Off),
    ] {
        let set = with(
            mixer,
            &mixer.replace(
                "<DeviceChain>",
                &format!("<DeviceChain><MainSequencer><MonitoringEnum Value=\"{value}\" /></MainSequencer>"),
            ),
        );
        assert_eq!(set.tracks[0].monitoring, Some(monitoring));
    }
    let wrong = SMALL.replace(
        mixer,
        "<DeviceChain><MainSequencer><MonitoringEnum Value=\"3\" /></MainSequencer><AudioInputRouting>",
    );
    assert!(Set::from_xml(wrong.as_bytes()).is_err());
}

#[test]
fn a_solo_of_a_track_is_told() {
    assert!(!small().tracks[0].soloed);
    let speaker = "<Speaker><Manual Value=\"true\" /></Speaker>\n      <Volume>";
    let set = with(speaker, &format!("<SoloSink Value=\"true\" />{speaker}"));
    assert!(set.tracks[0].soloed);
    assert_eq!(set.tracks[0].besides, [""; 0]);
}

#[test]
fn a_clip_that_moves_something_is_an_automation() {
    let mixer = "<DeviceChain>\n     <AudioInputRouting>";
    let clip = "<DeviceChain><MainSequencer><ClipSlotList><ClipEnvelope /></ClipSlotList></MainSequencer><AudioInputRouting>";
    assert!(with(mixer, clip).tracks[0].automated);
}

#[test]
fn a_send_that_is_switched_off_and_has_a_level_is_told() {
    let on = r#"<EnabledByUser Value="true" />"#;
    let set = with(on, &on.replace("true", "false"));
    assert_eq!(set.tracks[0].besides, ["a send at 0.00 dB is switched off"]);
    // The return's own send is switched off and at silence.
    assert_eq!(small().tracks[1].besides, [""; 0]);
}

#[test]
fn a_level_has_no_more_digits_than_live_keeps() {
    assert_eq!(to_db(1.995_262_38), 6.0);
    assert_eq!(to_db(56.234_134), 35.0);
    assert_eq!(to_db(1.0), 0.0);
    assert_eq!(to_db(0.25), -12.041_2);
}

#[test]
fn what_has_to_be_there_is_missed() {
    for gone in [
        r#"<SendPreBool Id="0" Value="true" />"#,
        r#"<AudioOutputRouting><Target Value="AudioOut/External/M2" />"#,
        r#"<AudioInputRouting><Target Value="AudioIn/External/M0" />"#,
    ] {
        assert_eq!(SMALL.matches(gone).count(), 1, "{gone}");
        let left = if gone.contains("Target") {
            &gone[..gone.find("<Target").unwrap()]
        } else {
            ""
        };
        let error = Set::from_xml(SMALL.replace(gone, left).as_bytes());
        assert!(
            matches!(error, Err(SetError::Missing(_))),
            "{gone}: {error:?}"
        );
    }
}

#[test]
fn a_chain_without_its_devices_is_no_empty_chain() {
    let empty = r#"<DeviceChain><AudioToAudioDeviceChain Id="0"><Devices /></AudioToAudioDeviceChain></DeviceChain>"#;
    for left in [
        "",
        "<DeviceChain />",
        r#"<DeviceChain><AudioToAudioDeviceChain Id="0" /></DeviceChain>"#,
    ] {
        assert_eq!(SMALL.matches(empty).count(), 1);
        let error = Set::from_xml(SMALL.replace(empty, left).as_bytes());
        assert!(
            matches!(error, Err(SetError::Missing("devices of a chain"))),
            "{left}: {error:?}"
        );
    }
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

#[test]
fn what_became_another_in_a_track_is_told() {
    let was = &small().tracks[0];
    let now = |from: &str, to: &str| with(from, to).tracks[0].changes(was);
    assert_eq!(small().tracks[0].changes(was), [""; 0]);
    let rack = "DeviceChain/DeviceChain/Devices/AudioEffectGroupDevice";
    // A value deep inside, in Live's own words.
    let chain = format!("{rack}/Branches/AudioEffectBranch/DeviceChain/AudioToAudioDeviceChain");
    assert_eq!(
        now(r#"<Manual Value="80" />"#, r#"<Manual Value="90" />"#),
        [format!(
            "{chain}/Devices/Gate/SideChainEq/Freq/Manual is 90 and was 80"
        )]
    );
    // One of two with the same name.
    assert_eq!(
        now(
            r#"<Volume><Manual Value="0.0003162277571" /></Volume><Panorama>"#,
            r#"<Volume><Manual Value="1" /></Volume><Panorama>"#
        ),
        [format!(
            "{rack}/Branches/AudioEffectBranch#1/MixerDevice/Volume/Manual is 1 and was \
             0.0003162277571"
        )]
    );
    // Something that nobody here knows.
    let (from, unknown) = ("<Branches>", r#"<New Value="1" /><Branches>"#);
    assert_eq!(now(from, unknown), [format!("{rack} has other parts")]);
    let later = with(from, unknown);
    assert_eq!(was.changes(&later.tracks[0]).len(), 1);
    assert_eq!(
        now(
            r#"<Threshold><Manual Value="0.1" />"#,
            r#"<Threshold><Manual />"#
        ),
        [format!(
            "{chain}/Devices/Gate/Threshold/Manual is nothing and was 0.1"
        )]
    );
    // A knob that is called as something that is only shown.
    let knob = |value: &str| {
        let knob = format!(r#"<Color><Manual Value="{value}" /></Color><Branches>"#);
        with("<Branches>", &knob)
    };
    assert_eq!(
        knob("0.9").tracks[0].changes(&knob("0.2").tracks[0]),
        [format!("{rack}/Color/Manual is 0.9 and was 0.2")]
    );
    // What a device of Max keeps is a text.
    let kept = |text: &str| with("<Branches>", &format!("<Blob>{text}</Blob><Branches>"));
    let (one, other) = (kept("1A"), kept("\n 1B "));
    assert_eq!(
        other.tracks[0].changes(&one.tracks[0]),
        [format!("{rack}/Blob has another text")]
    );
    let (one, other) = (kept("1A 2B"), kept("\n 1A\n 2B "));
    assert_eq!(other.tracks[0].changes(&one.tracks[0]), [""; 0]);
}

#[test]
fn what_says_nothing_of_the_sound_is_no_change() {
    let was = &small().tracks[0];
    for (from, to) in [
        // Live counts its parts anew, and remembers what is shown.
        (r#"<StereoGain Id="1">"#, r#"<StereoGain Id="7">"#),
        (r#"<LomId Value="0" />"#, r#"<LomId Value="5" />"#),
        (r#"<UserName Value="Trim" />"#, r#"<UserName Value="In" />"#),
        // Somebody clicked on it.
        (
            "<Branches>",
            r#"<IsSelected Value="true" /><MacroColor.3 Value="5" /><Branches>"#,
        ),
        // The state of a plug-in.
        ("1A0B", "1A0C"),
        // Where the file of a device lies.
        (
            "<Branches>",
            r#"<RelativePath Value="a" /><RelativePathType Value="1" /><Path Value="b" /><Branches>"#,
        ),
    ] {
        let now = with(from, to);
        assert_eq!(now.tracks[0].changes(was), [""; 0], "{to}");
    }
}
