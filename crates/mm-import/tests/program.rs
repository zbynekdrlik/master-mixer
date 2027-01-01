//! The program as it is called, with files.

#![allow(clippy::unwrap_used, reason = "a test may fail this way")]

use std::io::Write as _;
use std::process::{Command, Output};

const SET: &str = include_str!("data/one.xml");
const SITE: &str = r#"
name = "One voice"
rate = 96000
block = 128
[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
replaces = "tracks 0"
"#;

/// The other track of the set, left out.
const LATER: &str = "\"tracks 1\" = \"comes later\"";

/// Calls the program with these texts as its files.
fn call(site: &str, left_out: &str) -> Output {
    call_with(SET, site, left_out)
}

fn call_with(xml: &str, site: &str, left_out: &str) -> Output {
    call_by_hand(xml, site, left_out, None)
}

/// Also with settings written by hand, which were read from [`SET`].
fn call_by_hand(xml: &str, site: &str, left_out: &str, by_hand: Option<&str>) -> Output {
    // Of its own, as the tests run beside each other.
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| folder.path().join(name);
    for (name, xml) in [("copy.als", xml), ("read.als", SET)] {
        let mut set = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        set.write_all(xml.as_bytes()).unwrap();
        std::fs::write(file(name), set.finish().unwrap()).unwrap();
    }
    std::fs::write(file("site.toml"), site).unwrap();
    std::fs::write(file("left-out.toml"), left_out).unwrap();
    let mut more = Vec::new();
    if let Some(by_hand) = by_hand {
        std::fs::write(file("by-hand.toml"), by_hand).unwrap();
        more.push(file("by-hand.toml"));
    }
    Command::new(env!("CARGO_BIN_EXE_mm-import"))
        // The files are beside the one that names them, and not where the program runs.
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["copy.als", "site.toml", "left-out.toml"].map(file))
        .args(more)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn it_prints_the_settings_and_tells_what_is_left_out() {
    let told = call(SITE, LATER);
    assert!(told.status.success(), "{told:?}");
    let settings: serde_json::Value = serde_json::from_slice(&told.stdout).unwrap();
    assert_eq!(settings["strips"]["voice"]["muted"], true);
    assert_eq!(
        text(&told.stderr).trim_end(),
        "left out: tracks 1: comes later"
    );
}

#[test]
fn settings_written_by_hand_hold_as_long_as_their_track() {
    let site = format!(
        "{SITE}[[strip]]\nid = \"wide\"\nname = \"Wide\"\nkind = \"bus\"\n\
         strips = [\"voice@after-mute\"]\ndevices = [{{ id = \"level\", own = \"gain\" }}]\n"
    );
    let by_hand = r#"
        ["tracks 1"]
        as-in = "read.als"
        ["tracks 1".strips.wide]
        trim_db = 15.5
        pan = 0
        fader_db = 0
        muted = false
        devices.level = { on = true, values = { gain-db = -3.5 } }
    "#;
    let told = call_by_hand(SET, &site, "", Some(by_hand));
    assert!(told.status.success(), "{told:?}");
    let settings: serde_json::Value = serde_json::from_slice(&told.stdout).unwrap();
    let wide = &settings["strips"]["wide"];
    assert_eq!(wide["trim_db"], 15.5);
    assert_eq!(wide["devices"]["level"]["values"]["gain-db"], -3.5);

    let (voice, later) = SET.split_at(SET.find("Later").unwrap());
    let later = later.replacen(
        "<Volume><Manual Value=\"1\" />",
        "<Volume><Manual Value=\"2\" />",
        1,
    );
    let told = call_by_hand(&format!("{voice}{later}"), &site, "", Some(by_hand));
    assert_eq!(told.status.code(), Some(1));
    assert_eq!(text(&told.stdout), "");
    assert_eq!(
        text(&told.stderr).trim_end(),
        "tracks 1: DeviceChain/Mixer/Volume/Manual is 2 and was 1"
    );

    // Of two sets it says which one cannot be read.
    let by_hand = by_hand.replace("read.als", "site.toml");
    let told = call_by_hand(SET, &site, "", Some(&by_hand));
    assert_eq!(told.status.code(), Some(1));
    let told = text(&told.stderr);
    assert!(told.contains("site.toml: this is no set of Live"), "{told}");
}

#[test]
fn it_tells_every_problem_and_prints_no_settings() {
    let told = call(SITE, "\"tracks 2\" = \"\"");
    assert_eq!(told.status.code(), Some(1));
    assert_eq!(text(&told.stdout), "");
    let problems: Vec<String> = text(&told.stderr).lines().map(str::to_owned).collect();
    assert_eq!(
        problems,
        [
            "tracks 1: no strip takes its place, and it is not left out",
            "tracks 2: it is left out and not in the set"
        ]
    );
    let told = call(&SITE.replace("card = [1]", "card = [0]"), "");
    assert_eq!(told.status.code(), Some(1));
    assert!(text(&told.stderr).contains("counted from 1"), "{told:?}");
}

/// A chain of a rack that only changes the level, to a quarter.
fn chain(name: &str, soloed: &str) -> String {
    format!(
        "<AudioEffectBranch><Name><EffectiveName Value=\"{name}\" /></Name>\
             <IsSoloed Value=\"{soloed}\" />\
             <DeviceChain><AudioToAudioDeviceChain><Devices /></AudioToAudioDeviceChain></DeviceChain>\
             <MixerDevice><Speaker><Manual Value=\"true\" /></Speaker>\
             <Volume><Manual Value=\"0.25\" /></Volume>\
             <Panorama><Manual Value=\"0\" /></Panorama></MixerDevice></AudioEffectBranch>"
    )
}

/// Two chains beside each other.
fn two_chains(solo: &str) -> String {
    let rack = format!(
        "<Devices><AudioEffectGroupDevice><On><Manual Value=\"true\" /></On>\
         <Branches>{}{}</Branches></AudioEffectGroupDevice></Devices>",
        chain("Here", solo),
        chain("Elsewhere", "false")
    );
    SET.replacen("<Devices />", &rack, 1)
}

#[test]
fn a_chain_that_is_silenced_by_a_solo_adds_nothing() {
    for (solo, db) in [("false", -6.02), ("true", -12.04)] {
        let told = call_with(&two_chains(solo), SITE, LATER);
        assert!(told.status.success(), "{told:?}");
        let settings: serde_json::Value = serde_json::from_slice(&told.stdout).unwrap();
        let trim = settings["strips"]["voice"]["trim_db"].as_f64().unwrap();
        assert!((trim - db).abs() < 0.01, "solo {solo}: {trim} dB");
    }
}

#[test]
fn what_would_sound_different_is_refused() {
    let input = r#"<MonitoringEnum Value="0" />"#;
    for (name, from, to, told) in [
        (
            "off",
            input,
            r#"<MonitoringEnum Value="2" />"#,
            "strip voice: its track lets nothing of its input through",
        ),
        (
            "auto",
            input,
            r#"<MonitoringEnum Value="1" />"#,
            "strip voice: its track lets its input through only while it is armed",
        ),
        (
            "solo",
            "<Mixer>",
            r#"<Mixer><SoloSink Value="true" />"#,
            "tracks 0: it is soloed, which silences the others",
        ),
        (
            "split",
            "<Mixer>",
            r#"<Mixer><PanMode Value="1" />"#,
            "strip voice: PanMode is 1",
        ),
        (
            "crossfader",
            "<Mixer>",
            r#"<Mixer><CrossFadeState Value="0" />"#,
            "strip voice: CrossFadeState is 0",
        ),
        (
            "delay",
            "<AutomationEnvelopes>",
            r#"<TrackDelay><Value Value="5" /></TrackDelay><AutomationEnvelopes>"#,
            "strip voice: TrackDelay is 5",
        ),
        (
            "frozen",
            "<AutomationEnvelopes>",
            r#"<Freeze Value="true" /><AutomationEnvelopes>"#,
            "strip voice: Freeze is true",
        ),
        (
            "clip",
            input,
            r#"<MonitoringEnum Value="0" /><ClipSlotList><ClipEnvelope /></ClipSlotList>"#,
            "strip voice: something in its track moves by itself",
        ),
        (
            "modulated",
            "<Mixer>",
            r#"<Mixer><ModulationSourceCount Value="1" />"#,
            "strip voice: ModulationSourceCount of Mixer is 1",
        ),
        (
            "modulation",
            "<LiveSet>",
            r"<LiveSet><SignalModulations><One /></SignalModulations>",
            "SignalModulations is there",
        ),
        (
            "routing",
            r#"<Target Value="AudioIn/External/M0" />"#,
            r#"<Target Value="AudioIn/External/M0" /><Gain Value="2" />"#,
            "strip voice: Gain is 2",
        ),
        (
            "devices",
            "<Devices />",
            "",
            "the set has no devices of a track",
        ),
        (
            "output",
            r#"<AudioOutputRouting><Target Value="AudioOut/None" /></AudioOutputRouting>"#,
            "",
            "the set has no output of a track",
        ),
    ] {
        let output = call_with(&SET.replacen(from, to, 1), SITE, LATER);
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        assert!(text(&output.stderr).contains(told), "{name}: {output:?}");
    }
}

/// One chain or device with what it says itself, and the macro that moves it.
#[test]
fn what_a_macro_moves_is_told_also_when_it_says_it_is_off() {
    let moved = r#"<KeyMidi><Channel Value="16" /></KeyMidi>"#;
    let on = |value: &str, by: &str| format!("<On>{by}<Manual Value=\"{value}\" /></On>");
    let chain = |speaker: &str, volume: &str| {
        format!(
            "<AudioEffectBranch><Name><EffectiveName Value=\"Moved\" /></Name>\
             <DeviceChain><AudioToAudioDeviceChain><Devices /></AudioToAudioDeviceChain></DeviceChain>\
             <MixerDevice><Speaker>{speaker}</Speaker><Volume>{volume}</Volume>\
             <Panorama><Manual Value=\"0\" /></Panorama></MixerDevice></AudioEffectBranch>"
        )
    };
    let (yes, no) = (r#"<Manual Value="true" />"#, r#"<Manual Value="false" />"#);
    let (full, silence) = (r#"<Manual Value="1" />"#, r#"<Manual Value="0.0003" />"#);
    let rack = |on: String, chain: String| {
        format!(
            "<AudioEffectGroupDevice>{on}<Branches>{chain}{}</Branches></AudioEffectGroupDevice>",
            self::chain("Beside", "false")
        )
    };
    for (name, device, told) in [
        (
            "utility",
            format!(
                "<StereoGain>{}<Gain><Manual Value=\"0.5\" /></Gain></StereoGain>",
                on("false", moved)
            ),
            "strip voice: On is moved by a macro",
        ),
        (
            "rack",
            rack(on("false", moved), chain(yes, full)),
            "strip voice: On is moved by a macro",
        ),
        (
            "device",
            format!("<Limiter>{}</Limiter>", on("false", moved)),
            "strip voice: the set has Limiter behind its last device",
        ),
        (
            "speaker",
            rack(on("true", ""), chain(&format!("{moved}{no}"), full)),
            "strip voice: chain \"Moved\": Speaker is moved by a macro",
        ),
        (
            "volume",
            rack(on("true", ""), chain(yes, &format!("{moved}{silence}"))),
            "strip voice: chain \"Moved\": Volume is moved by a macro",
        ),
    ] {
        let set = SET.replacen("<Devices />", &format!("<Devices>{device}</Devices>"), 1);
        let output = call_with(&set, SITE, LATER);
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        assert!(text(&output.stderr).contains(told), "{name}: {output:?}");
    }
}

/// A device of Max in a rack, which sends its sound on by a way of its own.
fn max(rack_on: &str, on: &str) -> String {
    let max = format!(
        "<Devices><MxDeviceAudioEffect><On><Manual Value=\"{on}\" /></On>\
         <PatchSlot><Value><MxPatchRef><FileRef>\
         <RelativePath Value=\"Some/Folder/Audio Sender.amxd\" />\
         </FileRef></MxPatchRef></Value></PatchSlot></MxDeviceAudioEffect></Devices>"
    );
    let chain = chain("Here", "false").replace("<Devices />", &max);
    format!(
        "<Devices><AudioEffectGroupDevice><On><Manual Value=\"{rack_on}\" /></On>\
         <Branches>{chain}</Branches></AudioEffectGroupDevice></Devices>"
    )
}

#[test]
fn a_track_that_is_left_out_and_open_is_told() {
    let (one, two) = SET.split_at(SET.find("<AudioTrack Id=\"6\">").unwrap());
    let open = two.replace(
        r#"<Speaker><Manual Value="false" />"#,
        r#"<Speaker><Manual Value="true" />"#,
    );
    let plays = open.replace("AudioOut/None", "AudioOut/External/S0");
    let two = two.to_owned();
    for (name, two, told) in [
        ("silent", open.clone(), "left out: tracks 1: comes later"),
        (
            "open",
            plays.clone(),
            "left out: tracks 1: comes later. In this copy it is open",
        ),
        (
            "max",
            two.replace("<Devices />", &max("true", "true")),
            "left out: tracks 1: comes later. In this copy Audio Sender.amxd is on in it",
        ),
        (
            "both",
            plays.replace("<Devices />", &max("true", "true")),
            "left out: tracks 1: comes later. In this copy it is open, Audio Sender.amxd is on in it",
        ),
        (
            "max-off",
            two.replace("<Devices />", &max("true", "false")),
            "left out: tracks 1: comes later",
        ),
        (
            "max-in-a-rack-that-is-off",
            two.replace("<Devices />", &max("false", "true")),
            "left out: tracks 1: comes later",
        ),
    ] {
        let output = call_with(&format!("{one}{two}"), SITE, LATER);
        assert!(output.status.success(), "{name}: {output:?}");
        assert_eq!(text(&output.stderr).trim_end(), told);
    }
}

#[test]
fn a_fader_at_its_top_is_taken_over() {
    let top = r#"<Volume><Manual Value="1.99526238" /></Volume>"#;
    let set = SET.replacen(r#"<Volume><Manual Value="1" /></Volume>"#, top, 1);
    let told = call_with(&set, SITE, LATER);
    assert!(told.status.success(), "{told:?}");
    let settings: serde_json::Value = serde_json::from_slice(&told.stdout).unwrap();
    assert_eq!(settings["strips"]["voice"]["fader_db"], 6.0);
}

#[test]
fn without_its_files_it_says_what_it_needs() {
    let told = Command::new(env!("CARGO_BIN_EXE_mm-import"))
        .arg("gone.als")
        .output()
        .unwrap();
    assert_eq!(told.status.code(), Some(2));
    assert!(text(&told.stderr).contains("<copy.als>"), "{told:?}");
}
