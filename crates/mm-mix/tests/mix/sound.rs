//! What is heard.

use std::time::Duration;

use astack_core::{Adjust, Insert};
use astack_dynamics::{GlueAttack, SumLimiterSettings};
use mm_mix::{Level, Mixer};
use mm_settings::{Change, DeviceSettings, PluginState, Values, What};
use mm_site::{Site, Tap};

use crate::{BLOCK, REST, close, device, hall, heard, mixer, plain, play};

/// Two voices, the later one named first in the alphabet, and their sum.
fn two() -> Site {
    hall(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [{ id = "eq", plugin = "Eq", without_db = 0 }]

        [[strip]]
        id = "band"
        name = "Band"
        kind = "input"
        card = [3, 4]
        devices = [{ id = "eq", plugin = "Eq", without_db = 0 }, { id = "level", own = "gain" }]

        [[strip]]
        id = "hall"
        name = "Hall"
        kind = "bus"
        strips = ["voice@after-mute", "band@after-mute"]

        [[output]]
        name = "Loudspeakers"
        card = [7, 8]
        from = "hall@after-mute"

        [[output]]
        name = "Subwoofer"
        card = [5]
        from = "hall@after-mute"
        "#,
    )
}

const SOUND: [(&str, [f64; 2]); 2] = [("voice", [0.1, 0.1]), ("band", [0.2, 0.04])];

#[test]
fn everything_is_set_as_the_settings_say() {
    let site = two();
    let mut settings = plain(&site);
    let voice = settings.strips.get_mut("voice").unwrap();
    (voice.trim_db, voice.fader_db) = (20.0, Some(-40.0));
    settings.strips.get_mut("band").unwrap().pan = -1.0;
    let level = device(&mut settings, "band", "level");
    level.values = Values::GainDb(-20.0);

    // The chains come in the order of the set-up file.
    let mut mixer = mixer(&site, &settings, &[], &[3.0, 0.5]);
    play(&mut mixer, 0, REST, &SOUND);
    let voice = 0.1 * 3.0 * 0.1;
    let band = 0.2 * 0.5 * 0.1 * 2f64.sqrt();
    let all = heard(&mixer);
    let channels: Vec<u16> = all.iter().map(|(card, _)| *card).collect();
    assert_eq!(channels, [7, 8, 5]);
    assert!(close(all[0].1, voice + band), "{all:?}");
    assert!(close(all[1].1, voice), "{all:?}");
    // One channel has both sides, 6 dB lower.
    assert!(close(all[2].1, voice + band / 2.0), "{all:?}");
    assert_eq!(mixer.controls.broken(), []);
}

#[test]
fn a_level_that_is_off_changes_nothing() {
    let site = two();
    let mut settings = plain(&site);
    let level = device(&mut settings, "band", "level");
    (level.values, level.on) = (Values::GainDb(-20.0), false);
    settings.strips.get_mut("voice").unwrap().fader_db = None;
    let mut mixer = mixer(&site, &settings, &[], &[1.0, 1.0]);
    play(&mut mixer, 0, REST, &SOUND);
    let all = heard(&mixer);
    assert!(close(all[0].1, 0.2) && close(all[1].1, 0.04), "{all:?}");
}

#[test]
fn a_fader_goes_evenly_to_its_level() {
    let site = two();
    let mut mixer = mixer(&site, &plain(&site), &[], &[1.0, 0.0]);
    play(&mut mixer, 0, REST, &SOUND);
    assert!(close(heard(&mixer)[1].1, 0.1));
    let blocks = 100;
    let time = Duration::from_secs_f64((blocks * BLOCK) as f64 / f64::from(site.rate));
    mixer.controls.fade("voice", -40.0, time).unwrap();
    for (from, wanted) in [(0, 0.01), (1, 0.001)] {
        play(&mut mixer, REST + from * 50, 50, &SOUND);
        let heard = heard(&mixer)[1].1;
        assert!((heard / wanted - 1.0).abs() < 1e-3, "{heard} {wanted}");
    }
    let nobody = mixer.controls.fade("nobody", 0.0, time);
    assert!(nobody.is_err());
}

#[test]
fn a_place_is_heard_where_it_is_asked_for() {
    let site = two();
    let mut settings = plain(&site);
    let voice = settings.strips.get_mut("voice").unwrap();
    (voice.trim_db, voice.fader_db, voice.muted) = (20.0, Some(-20.0), true);
    let places = [
        "in",
        "behind eq",
        "before-fader",
        "after-fader",
        "after-mute",
    ];
    let also = places.map(|place| format!("voice@{place}").parse::<Tap>().unwrap());
    let mut mixer = mixer(&site, &settings, &also, &[0.5, 1.0]);
    play(&mut mixer, 0, REST, &SOUND);
    let left = |place| mixer.sound.engine.output(place, 128)[0][127];
    let levels: Vec<f64> = mixer
        .sound
        .places
        .iter()
        .map(|place| left(*place))
        .collect();
    for (level, wanted) in levels.iter().zip([1.0, 0.5, 0.5, 0.05, 0.0]) {
        assert!(close(*level, wanted), "{levels:?}");
    }
    assert_eq!(levels.len(), 5);
}

#[test]
fn a_gate_and_a_compressor_work_as_they_are_set() {
    let site = hall(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [{ id = "gate", own = "gate" }, { id = "comp", own = "compressor" }]

        [[output]]
        name = "Voice"
        card = [1]
        from = "voice@after-mute"
        "#,
    );
    let db = |level: f64| 20.0 * level.log10();
    let out = |input: f64, gate: bool, compressor: bool| {
        let mut settings = plain(&site);
        device(&mut settings, "voice", "gate").on = gate;
        device(&mut settings, "voice", "comp").on = compressor;
        let mut mixer = mixer(&site, &settings, &[], &[]);
        play(&mut mixer, 0, REST, &[("voice", [input; 2])]);
        db(heard(&mixer)[0].1)
    };
    // -60 dB is below the gate, 0 dB above the compressor.
    for (input, gate, compressor, wanted) in [
        (0.001, true, true, -100.0),
        (0.001, false, true, -60.0),
        (1.0, true, true, -10.0),
        (1.0, true, false, 0.0),
    ] {
        let level = out(input, gate, compressor);
        assert!((level - wanted).abs() < 0.1, "{level} and not {wanted}");
    }
}

/// A voice whose filter hears another place.
fn filtered(key: &str) -> Site {
    hall(&format!(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [
            {{ id = "eq", own = "gain" }},
            {{ id = "filter", plugin = "Filter", key = "{key}", without_db = 0 }},
        ]

        [[strip]]
        id = "band"
        name = "Band"
        kind = "input"
        card = [3]

        [[strip]]
        id = "hall"
        name = "Hall"
        kind = "bus"
        strips = ["voice@after-mute", "band@after-mute"]

        [[strip]]
        id = "dry"
        name = "Dry"
        kind = "bus"
        strips = ["voice@behind eq"]

        [[strip]]
        id = "room"
        name = "Room"
        kind = "bus"
        strips = ["hall@in", "dry@after-mute"]

        [[output]]
        name = "Voice"
        card = [1]
        from = "voice@after-mute"
        "#
    ))
}

#[test]
fn a_filter_hears_the_loudspeakers_of_the_block_before() {
    // Its second block is without what was heard of the first one: the bus, the
    // one behind it, which has the voice twice, and the filter's own way out.
    for (key, second) in [
        ("hall@in", 0.0),
        ("room@after-mute", -0.5),
        ("voice@behind filter", 0.0),
        ("voice@after-mute", 0.0),
    ] {
        let site = filtered(key);
        let mut mixer = mixer(&site, &plain(&site), &[], &[1.0]);
        // Silence, until everything rests.
        play(&mut mixer, 0, REST, &[("voice", [0.0; 2])]);
        for (block, wanted) in [(REST, 0.5), (REST + 1, second)] {
            play(&mut mixer, block, 1, &[("voice", [0.5; 2])]);
            let level = heard(&mixer)[0].1;
            assert!(close(level, wanted), "{key}: {level} and not {wanted}");
        }
    }
}

#[test]
fn what_is_there_already_is_heard_in_the_same_block() {
    for (key, wanted) in [
        ("band@after-mute", 0.3),
        ("voice@in", 0.0),
        ("voice@behind eq", 0.0),
        ("dry@after-mute", 0.0),
    ] {
        let site = filtered(key);
        let mut mixer = mixer(&site, &plain(&site), &[], &[1.0]);
        play(&mut mixer, 0, REST, &[]);
        play(
            &mut mixer,
            REST,
            1,
            &[("voice", [0.5; 2]), ("band", [0.2; 2])],
        );
        let level = heard(&mixer)[0].1;
        assert!(close(level, wanted), "{key}: {level}");
    }
}

#[test]
fn what_is_no_sound_is_told_with_its_strip() {
    let site = two();
    let mut mixer = mixer(&site, &plain(&site), &[], &[1.0, f64::NAN]);
    play(
        &mut mixer,
        0,
        2,
        &[("voice", [f64::NAN; 2]), ("band", [0.1; 2])],
    );
    let broken = mixer.controls.broken();
    let names: Vec<&str> = broken.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["voice", "band: Eq"]);
    assert!(broken.iter().all(|(_, blocks)| *blocks == 2), "{broken:?}");
}

#[test]
fn a_device_of_ours_that_breaks_is_told_by_its_name() {
    for loud in ["gain", "glue", "multiband"] {
        let site = hall(&format!(
            "[[strip]]\nid = \"voice\"\nname = \"Voice\"\nkind = \"input\"\ncard = [1]\n\
             devices = [{{ id = \"first\", own = \"gain\" }}, {{ id = \"{loud}\", own = \"{loud}\" }}]\n"
        ));
        let mut settings = plain(&site);
        match &mut device(&mut settings, "voice", loud).values {
            Values::GainDb(db) => *db = 30.0,
            // Slow enough to let the beginning through.
            Values::Glue(glue) => (glue.gain_db, glue.attack) = (36.0, GlueAttack::Ms30),
            Values::Multiband(bands) => bands.gain_db = 24.0,
            other => panic!("{other:?}"),
        }
        let mut mixer = mixer(&site, &settings, &[], &[]);
        // Far too loud, but still taken for a sound, until it is louder by that.
        play(&mut mixer, 0, REST, &[("voice", [1e5; 2])]);
        let broken = mixer.controls.broken();
        let names: Vec<&str> = broken.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, [format!("voice: {loud}")]);
    }
}

#[test]
fn a_player_plays_what_is_written_to_it() {
    let site = hall(
        r#"
        [[strip]]
        id = "review"
        name = "Review"
        kind = "input"
        player = true

        [[output]]
        name = "Review"
        card = [1]
        from = "review@after-mute"
        "#,
    );
    let mut mixer = mixer(&site, &plain(&site), &[], &[]);
    let feed = mixer.controls.feeds.get_mut("review").unwrap();
    assert_eq!(feed.room(), 2 * 96_000);
    while feed.write([0.5, 0.25]) {}
    let review = mixer.controls.strip("review").unwrap();
    mixer
        .controls
        .graph
        .change()
        .play(review, 0)
        .give()
        .unwrap();
    play(&mut mixer, 0, REST, &[]);
    assert!(close(heard(&mixer)[0].1, (0.5 + 0.25) / 2.0));
}

#[test]
fn the_pilot_is_a_tone_without_a_break() {
    let mut site = two();
    assert!(
        mixer(&site, &plain(&site), &[], &[1.0, 1.0])
            .sound
            .pilot
            .is_none()
    );
    site.pilot = Some(vec![1, 2]);
    let mut mixer = mixer(&site, &plain(&site), &[], &[1.0, 1.0]);
    let pilot = mixer.sound.pilot.as_mut().unwrap();
    assert_eq!(pilot.card, [1, 2]);
    // Over the second after which it repeats, in blocks that do not fit into it.
    let mut sound = vec![0.0; 3 * 96_000];
    for block in sound.chunks_mut(1000 + 1) {
        pilot.play(block);
        // On its other channel it is the same.
        let mut other = vec![0.0; block.len()];
        pilot.again(&mut other);
        assert_eq!(block, other);
    }
    let step = std::f64::consts::TAU * 440.0 / 96_000.0;
    for (frame, sample) in sound.iter().enumerate() {
        let wanted = 10f64.powf(-3.5) * (step * frame as f64).sin();
        assert!((sample - wanted).abs() < 1e-12, "frame {frame}");
    }
}

#[test]
fn a_longer_piece_than_the_block_is_silent_behind_it() {
    let site = two();
    let mut mixer = mixer(&site, &plain(&site), &[], &[1.0, 1.0]);
    play(&mut mixer, 0, REST, &SOUND);
    let mut sound = [9.0; 128 + 2];
    mixer.sound.channels[1].read(&mixer.sound.engine, &mut sound);
    assert!(close(sound[127], 0.14), "{}", sound[127]);
    assert_eq!(sound[128..], [0.0; 2]);
}

#[test]
fn a_gate_goes_by_its_key() {
    let site = hall(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]

        [[strip]]
        id = "band"
        name = "Band"
        kind = "input"
        card = [3]
        devices = [{ id = "gate", own = "gate", key = "voice@in" }]

        [[output]]
        name = "Band"
        card = [1]
        from = "band@after-mute"
        "#,
    );
    let mut settings = plain(&site);
    let Values::Gate(gate) = &mut device(&mut settings, "band", "gate").values else {
        panic!("a gate")
    };
    gate.keyed = true;
    for (voice, wanted) in [(1.0, 0.5), (0.0, 0.005)] {
        let mut mixer = mixer(&site, &settings, &[], &[]);
        play(
            &mut mixer,
            0,
            REST,
            &[("voice", [voice; 2]), ("band", [0.5; 2])],
        );
        let level = heard(&mixer)[0].1;
        assert!((level - wanted).abs() < 1e-4, "{level} and not {wanted}");
    }
}

#[test]
fn a_level_gets_to_another_one_without_a_click() {
    let mut level = Level::new(0.0, true, 96_000);
    // 10 ms of sound at 1, and where it is at their end.
    let play = |level: &mut Level| {
        let (mut left, mut right) = ([1.0; 960], [1.0; 960]);
        level.process([&mut left, &mut right], [&[], &[]]);
        assert_eq!(left, right);
        (left[0], left[479], left[959])
    };
    level.adjust(&-20.0, true);
    let (first, half, last) = play(&mut level);
    assert!(
        first > 0.99 && close(half, 0.55) && close(last, 0.1),
        "{first} {half} {last}"
    );
    level.adjust(&-20.0, false);
    assert!(close(play(&mut level).2, 1.0));
    // What is no level changes nothing.
    level.adjust(&f64::NAN, true);
    assert!(close(play(&mut level).2, 1.0));
    // After a hole in the sound it is there at once.
    level.adjust(&-20.0, true);
    level.restart();
    assert!(close(play(&mut level).0, 0.1));
}

#[test]
fn a_change_while_it_plays_sounds_as_a_mixer_made_with_it() {
    let site = hall(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1, 2]
        devices = [
          { id = "level", own = "gain" },
          { id = "eq", plugin = "Eq", without_db = 0 },
          { id = "gate", own = "gate" },
          { id = "comp", own = "compressor" },
          { id = "glue", own = "glue" },
          { id = "bands", own = "multiband" },
          { id = "limit", own = "limiter" },
        ]

        [[strip]]
        id = "band"
        name = "Band"
        kind = "input"
        card = [3]

        [[output]]
        name = "Voice"
        card = [1, 2]
        from = "voice@after-mute"

        [[output]]
        name = "Band"
        card = [3]
        from = "band@after-mute"
        "#,
    );
    let before = plain(&site);
    let mut set = before.clone();
    let of = |strip: &str, what| Change {
        strip: strip.to_owned(),
        what,
    };
    let device = |id: &str, on, values| What::Device {
        id: id.to_owned(),
        set: DeviceSettings { on, values },
    };
    let Values::Gate(mut gate) = before.strips["voice"].devices["gate"].values.clone() else {
        panic!("a gate")
    };
    gate.threshold_db = -3.0;
    gate.floor_db = -10.0;
    let Values::Compressor(mut comp) = before.strips["voice"].devices["comp"].values.clone() else {
        panic!("a compressor")
    };
    comp.gain_db = 3.0;
    let Values::Glue(mut glue) = before.strips["voice"].devices["glue"].values.clone() else {
        panic!("a glue")
    };
    glue.gain_db = 2.0;
    let Values::Multiband(mut bands) = before.strips["voice"].devices["bands"].values.clone()
    else {
        panic!("three bands")
    };
    // What comes in is a steady level, which is in the low band.
    (bands.low.above_db, bands.low.above_ratio) = (-30.0, -0.5);
    let bands = Values::Multiband(bands);
    let limiter = Values::Limiter(SumLimiterSettings {
        gain_db: 3.0,
        ceiling_db: -12.0,
    });
    let steps = [
        vec![of("voice", What::TrimDb(-6.0)), of("voice", What::Pan(0.5))],
        vec![of("voice", What::FaderDb(Some(-10.0)))],
        vec![of("voice", device("level", true, Values::GainDb(4.0)))],
        vec![of("voice", device("gate", true, Values::Gate(gate)))],
        vec![of("voice", device("comp", true, Values::Compressor(comp)))],
        vec![of("voice", device("comp", false, Values::Compressor(comp)))],
        vec![of("voice", device("glue", true, Values::Glue(glue)))],
        vec![of("voice", device("bands", true, bands.clone()))],
        vec![of("voice", device("glue", false, Values::Glue(glue)))],
        vec![of("voice", device("bands", false, bands))],
        vec![of("voice", device("limit", true, limiter.clone()))],
        vec![of("voice", device("limit", false, limiter))],
        // It is not the mixer's to change: whoever hosts the plug-in switches it.
        vec![of(
            "voice",
            device("eq", false, Values::Plugin(PluginState(vec![7]))),
        )],
        vec![
            of("band", What::Muted(true)),
            of("voice", What::FaderDb(Some(0.0))),
        ],
        vec![
            of("band", What::Muted(false)),
            of("voice", What::FaderDb(None)),
        ],
    ];
    let sound = [("voice", [0.4, 0.3]), ("band", [0.2; 2])];
    let mut changed = mixer(&site, &before, &[], &[1.0]);
    play(&mut changed, 0, REST, &sound);
    let mut last = heard(&changed);
    for (nth, step) in steps.iter().enumerate() {
        set.change(&site, step).unwrap();
        changed.controls.change(step).unwrap();
        play(&mut changed, REST * (nth as u64 + 1), REST, &sound);
        let mut made = mixer(&site, &set, &[], &[1.0]);
        play(&mut made, 0, REST, &sound);
        let (now, wanted) = (heard(&changed), heard(&made));
        let is_same = now
            .iter()
            .zip(&wanted)
            .all(|(a, b)| (a.1 - b.1).abs() < 1e-6);
        assert!(is_same, "step {nth}: {now:?} and not {wanted:?}");
        assert_eq!(now == last, nth == 12, "step {nth}: {now:?} after {last:?}");
        last = now;
    }
}

#[test]
fn a_change_that_cannot_be_changes_nothing() {
    let site = two();
    let mut mixer = mixer(&site, &plain(&site), &[], &[1.0, 1.0]);
    play(&mut mixer, 0, REST, &SOUND);
    let before = heard(&mixer);
    let of = |strip: &str, what| Change {
        strip: strip.to_owned(),
        what,
    };
    let down = || of("voice", What::FaderDb(None));
    for wrong in [
        of("nobody", What::Pan(0.0)),
        of("voice", What::TrimDb(f64::NAN)),
    ] {
        mixer.controls.change(&[down(), wrong]).unwrap_err();
        play(&mut mixer, REST, REST, &SOUND);
        assert_eq!(heard(&mixer), before);
    }
}

#[test]
fn whoever_listens_hears_the_places_he_is_given() {
    let site = two();
    let mut mixer = mixer(&site, &plain(&site), &[], &[2.0, 0.5]);
    let change = |strip: &str, what| Change {
        strip: strip.into(),
        what,
    };
    let muted = change("voice", What::Muted(true));
    mixer.controls.change(&[muted]).unwrap();
    let taps: Vec<String> = { mixer.listeners.sounds.iter() }
        .map(|(tap, _)| tap.to_string())
        .collect();
    let places = ["in", "before-fader", "after-fader", "after-mute"];
    let wanted = ["voice", "band", "hall"].map(|strip| places.map(|at| format!("{strip}@{at}")));
    assert_eq!(taps, wanted.concat());
    let nth = |tap: &str| taps.iter().position(|has| has == tap).unwrap();
    let (band, voice) = (nth("band@in"), nth("voice@after-fader"));
    mixer.controls.listen(band, true).unwrap();
    mixer.controls.listen(voice, true).unwrap();
    assert!(mixer.controls.listen(taps.len(), true).is_err());
    let inputs = [("voice", [0.25, 0.25]), ("band", [0.1, 0.2])];
    let mut room = vec![0.0; 96_000];
    play(&mut mixer, 0, REST, &inputs);
    // Nobody took it for longer than it waits, and that is counted.
    let unheard = (0..taps.len()).filter(|nth| mixer.controls.unheard(*nth) > 0);
    assert_eq!(unheard.collect::<Vec<_>>(), [voice, band]);
    let mut last = |mixer: &mut Mixer| -> Vec<Option<[f32; 2]>> {
        let listeners = &mut mixer.listeners;
        let sounds = listeners.sounds.iter_mut().map(|(_, ears)| ears);
        let all = listeners.loudness.iter_mut().chain(sounds);
        let all = all.map(|ears| match ears.take(&mut room) {
            0 => None,
            samples => Some([room[samples - 2], room[samples - 1]]),
        });
        all.collect()
    };
    last(&mut mixer);
    play(&mut mixer, REST, 1, &inputs);
    let heard = last(&mut mixer);
    let close = |heard: Option<[f32; 2]>, wanted: [f32; 2]| {
        let heard = heard.unwrap();
        let is_close = |(a, b): (&f32, &f32)| (a - b).abs() < 1e-6;
        assert!(
            heard.iter().zip(&wanted).all(is_close),
            "{heard:?} {wanted:?}"
        );
    };
    // Of each strip before its fader and after its mute.
    let (loud, soft) = ([0.5, 0.5], [0.05, 0.1]);
    for (heard, wanted) in heard.iter().zip([loud, [0.0; 2], soft, soft, soft, soft]) {
        close(*heard, wanted);
    }
    let sounds = &heard[6..];
    assert_eq!(sounds.iter().flatten().count(), 2);
    close(sounds[band], [0.1, 0.2]);
    close(sounds[voice], loud);
    // And no more.
    mixer.controls.listen(band, false).unwrap();
    play(&mut mixer, REST + 1, REST, &inputs);
    last(&mut mixer);
    play(&mut mixer, 2 * REST + 1, 1, &inputs);
    assert_eq!(last(&mut mixer)[6 + band], None);
}
