//! What is taken over from a set that was made up, and what is refused.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::collections::BTreeMap;

use mm_import::{ByHand, ImportError};
use mm_set::{All, Chain, Device, Kind, Monitoring, Plugin, Set, Track};
use mm_settings::{PluginState, Settings, StripSettings, Values};
use mm_site::Site;

const SITE: &str = r#"
name = "Small hall"
rate = 96000
block = 128

[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
replaces = "tracks 0"
devices = [
  { id = "noise", plugin = "dfb", key = "room@before-fader", without_db = 0 },
  { id = "gate", own = "gate" },
  { id = "comp", own = "compressor" },
]

[[strip]]
id = "band"
name = "Band"
kind = "input"
card = [3, 4]
replaces = "tracks 1"

[[strip]]
id = "review"
name = "Review"
kind = "input"
player = true
replaces = "tracks 4"

[[strip]]
id = "hall"
name = "Hall"
kind = "bus"
strips = ["review@after-mute", "voice@after-mute", "band@after-mute"]
replaces = "return_tracks 0"

[[strip]]
id = "room"
name = "Room"
kind = "bus"
strips = ["hall@after-mute"]
replaces = "tracks 2"
devices = [{ id = "eq", plugin = "Pro-Q 4" }, { id = "level", own = "gain" }]

[[output]]
card = [5, 6]
name = "Loudspeakers"
from = "room@after-mute"
"#;

fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn own(tag: &str, pairs: &[(&str, &str)]) -> Device {
    Device {
        label: String::new(),
        on: true,
        second_input: None,
        besides: Vec::new(),
        kind: Kind::Own {
            tag: tag.to_owned(),
            values: values(pairs),
        },
    }
}

fn utility(gain: &str) -> Device {
    own(
        "StereoGain",
        &[
            ("Balance", "0"),
            ("BassMono", "false"),
            ("BassMonoAudition", "false"),
            ("BassMonoFrequency", "120"),
            ("ChannelMode", "1"),
            ("DcFilter", "false"),
            ("Gain", gain),
            ("LegacyGain", "0"),
            ("LegacyMode", "false"),
            ("MidSideBalance", "1"),
            ("MidSideBalanceOn", "true"),
            ("Mono", "false"),
            ("Mute", "false"),
            ("PhaseInvertL", "false"),
            ("PhaseInvertR", "false"),
            ("StereoWidth", "1"),
        ],
    )
}

fn gate() -> Device {
    own(
        "Gate",
        &[
            ("Attack", "3"),
            ("FlipMode", "0"),
            ("Gain", "-8"),
            ("Hold", "60"),
            ("Live8LegacyMode", "false"),
            ("LookAhead", "0"),
            ("Release", "150"),
            ("Return", "2"),
            ("SideChain/DryWet", "1"),
            ("SideChain/OnOff", "false"),
            ("SideChain/RoutedInput/Routable/Target", "AudioIn/None"),
            ("SideChainEq/Freq", "200"),
            ("SideChainEq/Gain", "0"),
            ("SideChainEq/Mode", "5"),
            ("SideChainEq/On", "false"),
            ("SideChainEq/Q", "0.7"),
            ("SideListen", "false"),
            ("Threshold", "0.01"),
        ],
    )
}

fn compressor() -> Device {
    own(
        "Compressor2",
        &[
            ("Attack", "1"),
            ("AutoReleaseControlOnOff", "false"),
            ("CrossfaderSmoothingTime", "10"),
            ("DryWet", "1"),
            ("ExpansionRatio", "1.15"),
            ("Gain", "1.5"),
            ("GainCompensation", "false"),
            ("IsOutputCurveVisible", "false"),
            ("Knee", "0.5"),
            ("LegacyEnvFollowerMode", "0"),
            ("LegacyModel", "1"),
            ("Live8LegacyMode", "false"),
            ("LogEnvelope", "true"),
            ("LookAhead", "0"),
            ("Model", "0"),
            ("Ratio", "4"),
            ("Release", "120"),
            ("ReleaseTimeLong", "1500"),
            ("ReleaseTimeShort", "15"),
            ("RmsTimeLong", "250"),
            ("RmsTimeShort", "8"),
            ("SideChain/DryWet", "1"),
            ("SideChain/OnOff", "false"),
            ("SideChainEq_Freq", "800"),
            ("SideChainEq_Gain", "0"),
            ("SideChainEq_Mode", "4"),
            ("SideChainEq_On", "false"),
            ("SideChainEq_Q", "0.7"),
            ("SideListen", "false"),
            ("Threshold", "0.1"),
            ("ViewMode", "1"),
        ],
    )
}

fn plugin(name: &str, state: &[u8]) -> Device {
    Device {
        label: String::new(),
        on: true,
        second_input: None,
        besides: Vec::new(),
        kind: Kind::Plugin(Plugin {
            name: name.to_owned(),
            class_id: "0".repeat(32),
            state: state.to_vec(),
            window_state: Vec::new(),
            settings: Vec::new(),
        }),
    }
}

fn chain(name: &str, heard: bool, devices: Vec<Device>) -> Chain {
    Chain {
        name: name.to_owned(),
        heard,
        level_db: Some(0.0),
        pan: 0.0,
        besides: Vec::new(),
        devices,
    }
}

fn rack(chains: Vec<Chain>) -> Device {
    Device {
        label: String::new(),
        on: true,
        second_input: None,
        besides: Vec::new(),
        kind: Kind::Rack(chains),
    }
}

fn off(mut device: Device) -> Device {
    device.on = false;
    device
}

fn track(id: u32, input: &str, output: &str, sends: Option<f64>, devices: Vec<Device>) -> Track {
    Track {
        id,
        name: format!("Track {id}"),
        is_return: false,
        input: Some(input.to_owned()),
        monitoring: Some(Monitoring::In),
        output: output.to_owned(),
        fader_db: Some(0.0),
        pan: 0.0,
        muted: false,
        soloed: false,
        sends_db: vec![sends],
        automated: false,
        besides: Vec::new(),
        devices,
        all: All::default(),
    }
}

/// The set of the small hall: the voice, the band, the room, something that is
/// not taken over, the review player, and the sum.
fn set() -> Set {
    let mut noise = plugin("dfb", &[7]);
    noise.second_input = Some("AudioIn/Track.12/PostFxOut".to_owned());
    let chains = vec![
        chain("In use", true, vec![off(gate()), compressor()]),
        chain("Old", false, vec![own("Eq8", &[])]),
    ];
    let mut voice = vec![utility("2"), noise, rack(chains)];
    voice.push(off(own("Tuner", &[])));
    let none = "AudioOut/None";
    let level = vec![chain("Here", true, vec![utility("0.25")])];
    let room = vec![plugin("Pro-Q 4", &[1, 2]), rack(level)];
    let speakers = "AudioOut/External/S2";
    let mut tracks = vec![
        track(10, "AudioIn/External/M0", none, Some(0.0), voice),
        track(
            11,
            "AudioIn/External/S1",
            none,
            Some(0.0),
            vec![utility("1")],
        ),
        track(12, "AudioIn/Track.20/TrackOut", speakers, None, room),
        track(13, "AudioIn/None", none, None, vec![own("Hybrid", &[])]),
        track(14, "AudioIn/External/M0", none, Some(0.0), vec![]),
        track(20, "AudioIn/External/S0", none, None, vec![]),
    ];
    tracks[0].fader_db = Some(-4.5);
    tracks[0].pan = 0.25;
    tracks[1].muted = true;
    tracks[1].fader_db = None;
    tracks[4].monitoring = Some(Monitoring::Off);
    tracks[5].is_return = true;
    Set {
        creator: "a test".to_owned(),
        tracks,
        sends_before_fader: vec![false],
        besides: Vec::new(),
    }
}

fn left_out() -> BTreeMap<String, String> {
    values(&[("tracks 3", "the reverb comes later")])
}

/// With nothing written by hand.
fn import(
    set: &Set,
    site: &Site,
    left_out: &BTreeMap<String, String>,
) -> Result<Settings, ImportError> {
    mm_import::import(set, site, left_out, &BTreeMap::new())
}

fn taken(set: &Set) -> Settings {
    import(set, &Site::parse(SITE).unwrap(), &left_out()).unwrap()
}

/// The problems after this was done to the set.
fn problems(change: impl FnOnce(&mut Set)) -> Vec<String> {
    let mut set = set();
    change(&mut set);
    let site = Site::parse(SITE).unwrap();
    import(&set, &site, &left_out())
        .unwrap_err()
        .problems()
        .to_vec()
}

/// The problems with the small hall's set-up file after one change of it.
fn site_problems(from: &str, to: &str) -> Vec<String> {
    assert_eq!(SITE.matches(from).count(), 1, "{from}");
    let site = Site::parse(&SITE.replace(from, to)).unwrap();
    import(&set(), &site, &left_out())
        .unwrap_err()
        .problems()
        .to_vec()
}

/// Changes one value of one of Live's own devices.
fn put(device: &mut Device, name: &str, value: &str) {
    let Kind::Own { values, .. } = &mut device.kind else {
        panic!("{device:?}")
    };
    values.insert(name.to_owned(), value.to_owned());
}

/// What is in the first chain of the voice's rack: the gate and the compressor.
fn in_use(set: &mut Set) -> &mut Chain {
    let Kind::Rack(chains) = &mut set.tracks[0].devices[2].kind else {
        panic!("no rack")
    };
    &mut chains[0]
}

fn close(is: f64, should: f64) {
    assert!((is - should).abs() < 1e-5, "{is} instead of {should}");
}

#[test]
fn levels_are_taken_over() {
    let settings = taken(&set());
    let voice = &settings.strips["voice"];
    close(voice.trim_db, 20.0 * 2.0_f64.log10());
    assert_eq!(
        (voice.fader_db, voice.pan, voice.muted),
        (Some(-4.5), 0.25, false)
    );
    let band = &settings.strips["band"];
    close(band.trim_db, 0.0);
    assert_eq!((band.fader_db, band.muted), (None, true));
    assert_eq!(settings.strips.len(), 5);
}

#[test]
fn devices_are_taken_over_also_those_that_are_off() {
    let settings = taken(&set());
    let devices = &settings.strips["voice"].devices;
    assert_eq!(
        devices["noise"].values,
        Values::Plugin(PluginState(vec![7]))
    );
    assert!(devices["noise"].on && !devices["gate"].on && devices["comp"].on);
    let Values::Gate(gate) = devices["gate"].values else {
        panic!("{devices:?}")
    };
    close(gate.threshold_db, -40.0);
    assert_eq!(
        (gate.return_db, gate.floor_db, gate.hold_ms),
        (2.0, -8.0, 60.0)
    );
    assert_eq!((gate.attack_ms, gate.release_ms), (3.0, 150.0));
    assert!(!gate.flip && !gate.keyed);
    let Values::Compressor(comp) = devices["comp"].values else {
        panic!("{devices:?}")
    };
    close(comp.threshold_db, -20.0);
    assert_eq!((comp.ratio, comp.knee_db, comp.gain_db), (4.0, 0.5, 1.5));
    assert_eq!((comp.attack_ms, comp.release_ms), (1.0, 120.0));
}

#[test]
fn a_gain_behind_a_device_has_a_device_of_its_own() {
    let settings = taken(&set());
    let room = &settings.strips["room"];
    close(room.trim_db, 0.0);
    let Values::GainDb(db) = room.devices["level"].values else {
        panic!("{room:?}")
    };
    close(db, 20.0 * 0.25_f64.log10());
    assert_eq!(
        site_problems(", { id = \"level\", own = \"gain\" }]", "]"),
        ["strip room: the set has a gain of -12.04 dB behind its last device"]
    );
}

/// It may be on in Live, and do nothing by that setting.
#[test]
fn a_plug_in_with_a_setting_for_its_switch_is_on_by_that() {
    let noise = "plugin = \"dfb\"";
    let words = "switch = \"Amount\", mute = \"Muted\"";
    let site = Site::parse(&SITE.replace(noise, &format!("{noise}, {words}"))).unwrap();
    let taken = |is_on: bool, settings: &[(&str, &str)]| {
        let mut set = set();
        let found = &mut set.tracks[0].devices[1];
        found.on = is_on;
        let Kind::Plugin(plugin) = &mut found.kind else {
            panic!("{found:?}")
        };
        let settings = settings.iter();
        plugin.settings = (settings.map(|(is, at)| ((*is).into(), (*at).into()))).collect();
        import(&set, &site, &left_out())
            .map(|settings| settings.strips["voice"].devices["noise"].on)
            .map_err(|error| error.problems().join("; "))
    };
    let (muted, amount) = (("Muted", "1"), |at| ("Amount", at));
    assert_eq!(taken(true, &[muted, amount("1")]), Ok(true));
    assert_eq!(taken(true, &[muted, amount("0")]), Ok(false));
    assert_eq!(taken(false, &[muted, amount("1")]), Ok(false));
    for (settings, why) in [
        (
            vec![muted, amount("0.5")],
            "its Amount is 0.5 in the set, and a switch is 0 or 1",
        ),
        (vec![muted], "the set has no Amount of it"),
        (vec![amount("1")], "the set has no Muted of it"),
        (
            vec![amount("1"), muted, amount("1")],
            "it has two settings Amount in the set",
        ),
    ] {
        let why = format!("strip voice: device noise: {why}");
        assert_eq!(taken(true, &settings), Err(why));
    }
}

#[test]
fn a_gain_is_found_behind_a_device_that_is_off() {
    let mut set = set();
    let old = off(plugin("Pro-Q 4", &[9]));
    set.tracks[2].devices.insert(1, old.clone());
    set.tracks[2].devices.push(old);
    set.tracks[0].devices.insert(0, off(gate()));
    let settings = taken(&set);
    let Values::GainDb(db) = settings.strips["room"].devices["level"].values else {
        panic!("{settings:?}")
    };
    close(db, 20.0 * 0.25_f64.log10());
    close(settings.strips["voice"].trim_db, 20.0 * 2.0_f64.log10());
}

#[test]
fn no_gain_behind_the_last_device_is_lost() {
    assert_eq!(
        problems(|set| {
            set.tracks[0].devices.push(off(own("Tuner", &[])));
            set.tracks[0].devices.push(utility("0.5"));
        }),
        ["strip voice: the set has a gain of -6.02 dB behind its last device"]
    );
}

#[test]
fn chains_beside_each_other_add_up_when_they_only_change_the_level() {
    let mut set = set();
    let mut loud = chain("Party", true, vec![utility("0.25")]);
    loud.level_db = Some(20.0 * 2.0_f64.log10());
    let quiet = chain("Here", true, vec![utility("0.25"), off(gate())]);
    set.tracks[2].devices[1] = rack(vec![quiet, loud, chain("Dry", false, vec![])]);
    let room = &taken(&set).strips["room"];
    let Values::GainDb(db) = room.devices["level"].values else {
        panic!("{room:?}")
    };
    close(db, 20.0 * 0.75_f64.log10());
}

#[test]
fn chains_beside_each_other_with_devices_are_refused() {
    let told = problems(|set| {
        let Kind::Rack(chains) = &mut set.tracks[0].devices[2].kind else {
            panic!("no rack")
        };
        chains[1].heard = true;
    });
    assert_eq!(
        told,
        ["strip voice: chain \"In use\" has devices and plays beside another one"]
    );
}

#[test]
fn a_rack_that_changes_the_sound_by_itself_is_refused() {
    assert_eq!(
        problems(|set| in_use(set).pan = 1.0),
        ["strip voice: chain \"In use\" has a pan of 1"]
    );
    assert_eq!(
        problems(|set| in_use(set).pan = -0.002),
        ["strip voice: chain \"In use\" has a pan of -0.002"]
    );
    assert_eq!(
        problems(|set| in_use(set).heard = false),
        ["strip voice: a rack without a chain that is heard, which is silence"]
    );
    assert_eq!(
        problems(|set| in_use(set).level_db = None),
        ["strip voice: a gain that is silence"]
    );
}

#[test]
fn a_pan_that_a_mouse_left_at_the_centre_is_none() {
    let mut set = set();
    in_use(&mut set).pan = 0.001;
    assert_eq!(taken(&set), taken(&self::set()));
}

#[test]
fn what_the_set_has_besides_is_told_where_it_is_heard() {
    let what = || {
        vec![
            "Newer is 3".to_owned(),
            "Gain is moved by a macro".to_owned(),
        ]
    };
    assert_eq!(
        problems(|set| set.tracks[1].besides = what()),
        [
            "strip band: Newer is 3",
            "strip band: Gain is moved by a macro"
        ]
    );
    assert_eq!(
        problems(|set| set.tracks[0].devices[0].besides = what()),
        ["strip voice: Newer is 3, Gain is moved by a macro"]
    );
    assert_eq!(
        problems(|set| set.tracks[0].devices[1].besides = what()),
        ["strip voice: noise: Newer is 3, Gain is moved by a macro"]
    );
    assert_eq!(
        problems(|set| set.tracks[0].devices[2].besides = what()),
        ["strip voice: Newer is 3, Gain is moved by a macro"]
    );
    assert_eq!(
        problems(|set| in_use(set).besides = what()),
        ["strip voice: chain \"In use\": Newer is 3, Gain is moved by a macro"]
    );
    // One that is off has its values in the settings, for when it is used.
    assert_eq!(
        problems(|set| in_use(set).devices[0].besides = what()),
        ["strip voice: gate: Newer is 3, Gain is moved by a macro"]
    );
    // And what is not heard and not taken over may have anything.
    let mut set = set();
    set.tracks[0].devices[3].besides = what();
    set.tracks[3].besides = what();
    let mut listen = off(rack(vec![]));
    listen.besides = what();
    let mut trim = off(utility("3"));
    trim.besides = what();
    set.tracks[1].devices.extend([listen, trim]);
    let Kind::Rack(chains) = &mut set.tracks[0].devices[2].kind else {
        panic!("no rack")
    };
    chains[1].besides = what();
    assert_eq!(taken(&set), taken(&self::set()));
}

#[test]
fn a_track_has_to_let_through_what_its_strip_does() {
    let lets = |track: usize, monitoring: Option<Monitoring>| {
        problems(|set| set.tracks[track].monitoring = monitoring)
    };
    assert_eq!(
        lets(0, None),
        ["strip voice: its track does not say when it lets its input through"]
    );
    for monitoring in [None, Some(Monitoring::In), Some(Monitoring::Auto)] {
        assert_eq!(
            lets(4, monitoring),
            ["strip review: its track lets an input through besides what it plays"]
        );
    }
    // Without an input there is nothing to let through, and a return always does.
    let mut set = set();
    set.tracks[4].input = Some("AudioIn/None".to_owned());
    set.tracks[4].monitoring = Some(Monitoring::In);
    set.tracks[5].monitoring = None;
    assert_eq!(taken(&set), taken(&self::set()));
}

#[test]
fn what_is_open_can_be_heard() {
    let open = |change: &dyn Fn(&mut Set)| {
        let mut set = set();
        change(&mut set);
        mm_import::heard(&set)["tracks 3"] == ["it is open"]
    };
    // It plays nowhere and sends nothing.
    assert!(!open(&|_| {}));
    let plays = |set: &mut Set| set.tracks[3].output = "AudioOut/External/S0".to_owned();
    let sends = |set: &mut Set| set.tracks[3].sends_db = vec![Some(-3.0)];
    let down = |set: &mut Set| set.tracks[3].fader_db = None;
    let muted = |set: &mut Set| set.tracks[3].muted = true;
    assert!(open(&|set| plays(set)));
    assert!(open(&|set| sends(set)));
    assert!(!open(&|set| (plays(set), down(set)).1));
    assert!(!open(&|set| (sends(set), down(set)).1));
    assert!(!open(&|set| (plays(set), muted(set)).1));
    assert!(!open(&|set| (sends(set), muted(set)).1));
    // What is sent before the fader goes out also with the fader down, and muted.
    for closed in [down, muted] {
        assert!(open(&|set| {
            sends(set);
            closed(set);
            set.sends_before_fader = vec![true];
        }));
    }
}

#[test]
fn a_device_of_max_is_named_once_and_also_without_a_name() {
    let max = |path: &str| {
        let file = "PatchSlot/Value/MxPatchRef/FileRef/RelativePath";
        own("MxDeviceAudioEffect", &[(file, path)])
    };
    let mut set = set();
    let chains = vec![
        chain("Here", true, vec![max("b.amxd"), off(max("off.amxd"))]),
        chain("Old", false, vec![max("old.amxd")]),
    ];
    set.tracks[3].devices = vec![
        max("x/b.amxd"),
        own("MxDeviceAudioEffect", &[]),
        rack(chains),
        plugin("dfb", &[1]),
    ];
    assert_eq!(
        mm_import::heard(&set)["tracks 3"],
        ["a device of Max is on in it", "b.amxd is on in it"]
    );
}

#[test]
fn a_solo_anywhere_silences_the_others() {
    assert_eq!(
        problems(|set| set.tracks[3].soloed = true),
        ["tracks 3: it is soloed, which silences the others"]
    );
}

#[test]
fn an_output_that_only_the_set_up_file_has_is_told() {
    assert_eq!(
        problems(|set| set.tracks[2].output = "AudioOut/None".to_owned()),
        [
            "strip room: the set-up file plays it on channel 5 and 6 of the card, and the set \
             does not"
        ]
    );
}

#[test]
fn a_sound_taken_before_a_trim_is_told() {
    let site = SITE.replace("hall@after-mute\"]", "hall@in\"]");
    let site = site.replace("room@before-fader", "voice@in");
    let site = Site::parse(&site).unwrap();
    let mut set = set();
    set.tracks[2].input = Some("AudioIn/Track.20/PreFxOut".to_owned());
    set.tracks[0].devices[1].second_input = Some("AudioIn/Track.10/PreFxOut".to_owned());
    set.tracks[0].devices.remove(0);
    assert_eq!(import(&set, &site, &left_out()).unwrap().strips.len(), 5);
    set.tracks[5].devices.push(utility("2"));
    set.tracks[0].devices.insert(0, utility("0.5"));
    assert_eq!(
        import(&set, &site, &left_out()).unwrap_err().problems(),
        [
            "strip voice: the set takes voice before its trim of -6.02 dB, and the mixer behind it",
            "strip room: the set takes hall before its trim of 6.02 dB, and the mixer behind it",
        ]
    );
}

#[test]
fn a_rack_that_is_off_is_passed_by() {
    let mut set = set();
    set.tracks[1]
        .devices
        .push(off(rack(vec![chain("Listen", false, vec![])])));
    set.tracks[1].devices.push(off(utility("3")));
    close(taken(&set).strips["band"].trim_db, 0.0);
}

#[test]
fn a_device_the_mixer_would_not_have_is_refused() {
    assert_eq!(
        problems(|set| set.tracks[1].devices.push(own("Eq8", &[]))),
        ["strip band: the set has Eq8 behind its last device"]
    );
    assert_eq!(
        problems(|set| set.tracks[0].devices.insert(1, own("Eq8", &[]))),
        ["strip voice: the set has Eq8 where device noise should be"]
    );
    assert_eq!(
        problems(|set| {
            set.tracks[2].devices.remove(0);
        }),
        // What is left of it is the gain, which is the trim then.
        ["strip room: the set has no device eq"]
    );
    assert_eq!(
        problems(|set| set.tracks[2].devices.clear()),
        ["strip room: the set has no device eq"]
    );
}

#[test]
fn a_gain_between_devices_is_not_lost() {
    assert_eq!(
        problems(|set| set.tracks[0].devices.insert(2, utility("0.5"))),
        ["strip voice: the set has a gain of -6.02 dB before device gate"]
    );
}

#[test]
fn a_value_that_does_something_else_is_refused() {
    assert_eq!(
        problems(|set| put(&mut in_use(set).devices[1], "Model", "1")),
        ["strip voice: comp: Model is 1, and only 0 is taken over"]
    );
    assert_eq!(
        problems(|set| put(&mut in_use(set).devices[0], "FlipMode", "1")),
        ["strip voice: gate: FlipMode is 1, and only 0 is taken over"]
    );
    assert_eq!(
        problems(|set| put(&mut in_use(set).devices[0], "Attack", "fast")),
        ["strip voice: gate: Attack is fast"]
    );
    assert_eq!(
        problems(|set| put(&mut in_use(set).devices[0], "Attack", "inf")),
        ["strip voice: gate: Attack is inf"]
    );
    assert_eq!(
        problems(|set| put(&mut in_use(set).devices[0], "Newer", "3")),
        ["strip voice: gate: Newer is 3, and it is not known"]
    );
    assert_eq!(
        problems(|set| put(&mut set.tracks[1].devices[0], "Mono", "true")),
        ["strip band: Utility \"\": Mono is true, and only false is taken over"]
    );
    // Out of the range of the shared gate.
    let told = problems(|set| put(&mut in_use(set).devices[0], "Hold", "5000"));
    assert!(
        told[0].starts_with("strip voice, device gate: a hold"),
        "{told:?}"
    );
}

#[test]
fn one_side_is_enough_for_one_channel_only() {
    let mut set = set();
    put(&mut set.tracks[0].devices[0], "ChannelMode", "0");
    assert!(taken(&set).strips.contains_key("voice"));
    assert_eq!(
        problems(|set| put(&mut set.tracks[1].devices[0], "ChannelMode", "0")),
        ["strip band: Utility \"\": ChannelMode is 0, and only 1 is taken over"]
    );
}

#[test]
fn a_way_that_is_another_one_is_told() {
    assert_eq!(
        problems(|set| set.tracks[0].input = Some("AudioIn/External/M6".to_owned())),
        [
            "strip voice: its sound comes from channel 7 of the card in the set, and from \
             channel 1 of the card in the set-up file"
        ]
    );
    assert_eq!(
        problems(|set| set.tracks[2].input = Some("AudioIn/Track.20/PreFxOut".to_owned())),
        [
            "strip room: its sound comes from hall@in in the set, and from hall@after-mute in \
             the set-up file"
        ]
    );
    assert_eq!(
        problems(|set| set.tracks[1].output = "AudioOut/External/S3".to_owned()),
        [
            "strip band: the set plays it on channel 7 and 8 of the card, and the set-up file does not"
        ]
    );
    assert_eq!(
        problems(|set| set.tracks[2].input = Some("AudioIn/Bluetooth".to_owned())),
        ["strip room: the way AudioIn/Bluetooth is not known"]
    );
    assert_eq!(
        problems(|set| set.tracks[2].input = Some("AudioIn/Track.13/TrackOut".to_owned())),
        ["strip room: AudioIn/Track.13/TrackOut is a track that no strip takes the place of"]
    );
}

#[test]
fn an_input_from_nowhere_is_told() {
    assert_eq!(
        problems(|set| set.tracks[0].input = Some("AudioIn/None".to_owned())),
        [
            "strip voice: its sound comes from nowhere in the set, and from channel 1 of the \
             card in the set-up file"
        ]
    );
}

#[test]
fn an_output_of_another_strip_is_not_this_one() {
    // The channels are those of the loudspeakers, which the room has.
    assert_eq!(
        problems(|set| set.tracks[1].output = "AudioOut/External/S2".to_owned()),
        [
            "strip band: the set plays it on channel 5 and 6 of the card, and the set-up file does not"
        ]
    );
}

#[test]
fn devices_that_are_not_taken_over_yet_are_named() {
    for (own_word, tag) in [
        ("glue", "GlueCompressor"),
        ("multiband", "MultibandDynamics"),
        ("limiter", "Limiter"),
    ] {
        let mut set = set();
        set.tracks[1].devices.push(own(tag, &[]));
        let band = "id = \"band\"\n";
        let device = format!("{band}devices = [{{ id = \"last\", own = \"{own_word}\" }}]\n");
        let site = Site::parse(&SITE.replace(band, &device)).unwrap();
        let error = import(&set, &site, &left_out()).unwrap_err();
        assert_eq!(
            error.problems(),
            [format!(
                "strip band: last: the values of {tag} are not taken over yet"
            )]
        );
    }
}

#[test]
fn what_is_sent_to_the_sum_has_to_be_what_the_sum_takes() {
    assert_eq!(
        problems(|set| set.tracks[1].sends_db = vec![None]),
        [
            "strip hall: its sound comes from voice@after-mute and review@after-mute in the \
             set, and from review@after-mute and voice@after-mute and band@after-mute in the \
             set-up file"
        ]
    );
    assert_eq!(
        problems(|set| set.tracks[1].sends_db = vec![Some(-3.0)]),
        ["strip hall: strip band sends -3.00 dB to it"]
    );
    let told = problems(|set| set.sends_before_fader = vec![true]);
    assert!(told[0].contains("voice@before-fader"), "{told:?}");
}

#[test]
fn a_level_that_changes_nothing_is_no_problem() {
    let mut set = set();
    set.tracks[0].sends_db = vec![Some(0.005)];
    set.tracks[1].sends_db = vec![Some(-0.005)];
    assert_eq!(taken(&set).strips.len(), 5);
    assert_eq!(
        problems(|set| set.tracks[1].sends_db = vec![Some(0.006)]),
        ["strip hall: strip band sends 0.01 dB to it"]
    );
}

#[test]
fn each_return_has_the_sends_that_go_to_it() {
    let mut set = set();
    // A second return, left out, to which only the band sends, and not with 0 dB.
    let mut second = track(21, "AudioIn/External/S0", "AudioOut/None", None, vec![]);
    second.is_return = true;
    set.tracks.push(second);
    for (track, db) in set.tracks.iter_mut().zip([None, Some(-7.0)]) {
        track.sends_db.push(db);
    }
    set.sends_before_fader.push(true);
    let site = Site::parse(SITE).unwrap();
    let left_out = values(&[("tracks 3", ""), ("return_tracks 1", "")]);
    assert_eq!(import(&set, &site, &left_out).unwrap(), taken(&self::set()));
    // And the first one is no longer the one that is asked for.
    let second = Site::parse(&SITE.replace("return_tracks 0", "return_tracks 1")).unwrap();
    let left_out = values(&[("tracks 3", ""), ("return_tracks 0", "")]);
    let told = import(&set, &second, &left_out).unwrap_err();
    assert!(
        told.problems()
            .contains(&"strip hall: strip band sends -7.00 dB to it".to_owned()),
        "{told}"
    );
}

#[test]
fn a_key_from_somewhere_else_is_told() {
    assert_eq!(
        problems(|set| set.tracks[0].devices[1].second_input = None),
        [
            "strip voice: device noise: its key comes from nowhere in the set, and from \
             room@before-fader in the set-up file"
        ]
    );
    assert_eq!(
        problems(|set| {
            set.tracks[0].devices[1].second_input = Some("AudioIn/External/M0".to_owned());
        }),
        ["strip voice: device noise: its key is the card"]
    );
}

#[test]
fn every_track_is_accounted_for() {
    let site = Site::parse(SITE).unwrap();
    let told = |left_out: &[(&str, &str)]| {
        let left_out = values(left_out);
        let error = import(&set(), &site, &left_out).unwrap_err();
        error.problems().to_vec()
    };
    assert_eq!(
        told(&[]),
        ["tracks 3: no strip takes its place, and it is not left out"]
    );
    assert_eq!(
        told(&[("tracks 3", ""), ("tracks 1", ""), ("return_tracks 1", "")]),
        [
            "tracks 1: it is left out, and strip band takes its place",
            "return_tracks 1: it is left out and not in the set"
        ]
    );
    assert_eq!(
        site_problems("replaces = \"tracks 1\"\n", ""),
        [
            "tracks 1: no strip takes its place, and it is not left out",
            "strip band: it takes the place of no track",
            "strip hall: its sound comes from voice@after-mute and review@after-mute in the \
             set, and from review@after-mute and voice@after-mute and band@after-mute in the \
             set-up file"
        ]
    );
}

#[test]
fn a_strip_of_a_track_that_is_not_there_is_told() {
    let told = site_problems("replaces = \"tracks 1\"", "replaces = \"tracks 9\"");
    assert!(
        told.contains(&"strip band: tracks 9 is not in the set".to_owned()),
        "{told:?}"
    );
}

/// A strip in front of the output.
const REVERB: &str = "[[strip]]\nid = \"reverb\"\nname = \"Reverb\"\nkind = \"bus\"\n\
                      strips = [\"voice@after-mute\"]\n\n[[output]]";

/// The set-up file with a strip that takes the place of no track by itself.
fn with_reverb() -> Site {
    Site::parse(&SITE.replace("[[output]]", REVERB)).unwrap()
}

/// Settings of these strips, written by hand for the track at this address.
fn by_hand(address: &str, strips: &[&str]) -> BTreeMap<String, ByHand> {
    let strip = StripSettings {
        trim_db: 15.0,
        pan: 0.0,
        fader_db: Some(-3.0),
        muted: false,
        devices: BTreeMap::new(),
    };
    let strips = strips.iter().map(|id| ((*id).to_owned(), strip.clone()));
    let hand = ByHand {
        as_in: set(),
        strips: strips.collect(),
    };
    BTreeMap::from([(address.to_owned(), hand)])
}

#[test]
fn what_is_written_by_hand_is_taken_as_it_is() {
    let hand = by_hand("tracks 3", &["reverb"]);
    let found = mm_import::import(&set(), &with_reverb(), &BTreeMap::new(), &hand).unwrap();
    assert_eq!(found.strips["reverb"], hand["tracks 3"].strips["reverb"]);
    let mut others = found;
    others.strips.remove("reverb");
    assert_eq!(others, taken(&set()));
}

#[test]
fn what_is_written_by_hand_has_one_place() {
    let told = |address: &str, strips: &[&str], left: &[(&str, &str)], change: fn(&mut Set)| {
        let mut hand = by_hand(address, strips);
        hand.values_mut().for_each(|hand| change(&mut hand.as_in));
        let error = mm_import::import(&set(), &with_reverb(), &values(left), &hand).unwrap_err();
        error.problems().to_vec()
    };
    let same = |_: &mut Set| {};
    assert_eq!(
        told("tracks 3", &["reverb"], &[("tracks 3", "")], same),
        ["tracks 3: it is left out, and its settings are written by hand"]
    );
    assert_eq!(
        told("tracks 1", &["reverb"], &[("tracks 3", "")], same),
        ["tracks 1: its settings are written by hand, and strip band takes its place"]
    );
    assert_eq!(
        told("tracks 8", &["reverb"], &[("tracks 3", "")], same),
        ["tracks 8: its settings are written by hand, and it is not in the set"]
    );
    assert_eq!(
        told("tracks 3", &["reverb", "band"], &[], same),
        ["strip band: it has its settings twice"]
    );
    assert_eq!(
        told("tracks 3", &["reverb", "old"], &[], same),
        ["strip old is set, and there is none"]
    );
    assert_eq!(
        told("tracks 3", &[], &[], same),
        ["strip reverb: it takes the place of no track"]
    );
    assert_eq!(
        told("tracks 3", &["reverb"], &[], |as_in| {
            as_in.tracks.truncate(3);
        }),
        ["tracks 3: it is not in the set that its settings were read from"]
    );
}

#[test]
fn what_is_written_by_hand_is_no_return() {
    let mut set = set();
    set.tracks[3].is_return = true;
    set.sends_before_fader.push(false);
    let hand = by_hand("return_tracks 0", &["reverb"]);
    let site = SITE.replace("return_tracks 0", "return_tracks 1");
    let site = site.replace("[[output]]", REVERB);
    let error = mm_import::import(&set, &Site::parse(&site).unwrap(), &BTreeMap::new(), &hand);
    let error = error.unwrap_err();
    let told = "return_tracks 0: a return cannot be written by hand, as what is sent to it is \
                not compared";
    assert!(error.problems().contains(&told.to_owned()), "{error}");
}

#[test]
fn what_is_written_by_hand_cannot_move() {
    let mut set = set();
    set.tracks[3].automated = true;
    let hand = by_hand("tracks 3", &["reverb"]);
    let error = mm_import::import(&set, &with_reverb(), &BTreeMap::new(), &hand).unwrap_err();
    assert_eq!(
        error.problems(),
        ["tracks 3: something in it moves by itself"]
    );
}

#[test]
fn the_error_has_every_problem_in_it() {
    let site = Site::parse(SITE).unwrap();
    let error = import(&set(), &site, &values(&[("tracks 8", "")])).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the set cannot be taken over: tracks 3: no strip takes its place, and it is not left \
         out; tracks 8: it is left out and not in the set"
    );
}

#[test]
fn what_moves_by_itself_is_told() {
    assert_eq!(
        problems(|set| set.tracks[1].automated = true),
        ["strip band: something in its track moves by itself"]
    );
}
