//! What is heard.

use astack_core::{Adjust, Insert};
use mm_mix::Level;
use mm_settings::Values;
use mm_site::{Site, Tap};

use crate::{REST, close, device, hall, heard, mixer, plain, play};

/// Two voices, the later one named first in the alphabet, and their sum.
fn two() -> Site {
    hall(
        r#"
        [[strip]]
        id = "voice"
        name = "Voice"
        kind = "input"
        card = [1]
        devices = [{ id = "eq", plugin = "Eq" }]

        [[strip]]
        id = "band"
        name = "Band"
        kind = "input"
        card = [3, 4]
        devices = [{ id = "eq", plugin = "Eq" }, { id = "level", own = "gain" }]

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
    assert_eq!(mixer.broken(), []);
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
    let left = |place| mixer.engine.output(place, 128)[0][127];
    let levels: Vec<f64> = mixer.places.iter().map(|place| left(*place)).collect();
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
            {{ id = "filter", plugin = "Filter", key = "{key}" }},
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
    let broken = mixer.broken();
    let names: Vec<&str> = broken.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["voice", "band: Eq"]);
    assert!(broken.iter().all(|(_, blocks)| *blocks == 2), "{broken:?}");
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
    let feed = mixer.feeds.get_mut("review").unwrap();
    assert_eq!(feed.room(), 2 * 96_000);
    while feed.write([0.5, 0.25]) {}
    let review = mixer.strip("review").unwrap();
    mixer.control.change().play(review, 0).give().unwrap();
    play(&mut mixer, 0, REST, &[]);
    assert!(close(heard(&mixer)[0].1, (0.5 + 0.25) / 2.0));
}

#[test]
fn the_pilot_is_a_tone_without_a_break() {
    let mut site = two();
    assert!(
        mixer(&site, &plain(&site), &[], &[1.0, 1.0])
            .pilot
            .is_none()
    );
    site.pilot = Some(vec![1, 2]);
    let mut mixer = mixer(&site, &plain(&site), &[], &[1.0, 1.0]);
    let pilot = mixer.pilot.as_mut().unwrap();
    assert_eq!(pilot.card, [1, 2]);
    // Over the second after which it repeats, in blocks that do not fit into it.
    let mut sound = vec![0.0; 3 * 96_000];
    for block in sound.chunks_mut(1000 + 1) {
        pilot.play(block);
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
    mixer.channels[1].read(&mixer.engine, &mut sound);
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
    let mut play = |level: &mut Level| {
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
