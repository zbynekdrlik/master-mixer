//! What surfaces play into strips. Their sound comes ahead of when it is heard, and they
//! are told how far it is.

use std::collections::BTreeMap;

use mm_mix::Controls;

use crate::wire::Playhead;

/// The strips that are played into.
#[derive(Default)]
pub(crate) struct Players(BTreeMap<String, Player>);

struct Player {
    /// The server's number of this playing.
    play: u64,
    /// The first frame of it in the strip's feed.
    from: u64,
    /// There was no room for what came.
    is_lost: bool,
}

impl Players {
    /// From now on the strip plays what is fed to it, and nothing of what was before.
    pub fn play(&mut self, controls: &mut Controls, strip: &str, play: u64) -> Result<(), String> {
        let (Some(feed), Some(id)) = (controls.feeds.get(strip), controls.strip(strip)) else {
            return Err("it is no player".into());
        };
        let from = feed.written();
        let begun = controls.graph.change().play(id, from).give();
        begun.map_err(|error| error.to_string())?;
        let player = Player {
            play,
            from,
            is_lost: false,
        };
        self.0.insert(strip.to_owned(), player);
        Ok(())
    }

    /// Left and right in turn.
    pub fn feed(
        &mut self,
        controls: &mut Controls,
        strip: &str,
        samples: &[f32],
    ) -> Result<(), String> {
        let feed = controls.feeds.get_mut(strip).ok_or("it is no player")?;
        let player = self.0.get_mut(strip).ok_or("nobody plays there")?;
        let (frames, _) = samples.as_chunks();
        // There is, as long as blocks are played: the server is not that far ahead.
        if player.is_lost || frames.iter().all(|frame| feed.write(*frame)) {
            return Ok(());
        }
        player.is_lost = true;
        tracing::error!(strip, "there is no room for what is played");
        quiet(controls, strip)
    }

    /// Quiet, without a click.
    pub fn stop(&mut self, controls: &mut Controls, strip: &str) -> Result<(), String> {
        self.0.remove(strip);
        quiet(controls, strip)
    }

    /// How far each one is.
    pub fn heard(&self, controls: &Controls) -> Vec<Playhead> {
        let all = self.0.iter().filter_map(|(strip, player)| {
            let next = controls.graph.played(controls.strip(strip)?);
            Some(Playhead {
                strip: strip.clone(),
                play: player.play,
                // What was before may be passed over still.
                frames: (!player.is_lost).then(|| next.saturating_sub(player.from)),
            })
        });
        all.collect()
    }
}

fn quiet(controls: &mut Controls, strip: &str) -> Result<(), String> {
    let id = controls.strip(strip).ok_or("it is not there")?;
    let stopped = controls.graph.change().stop(id).give();
    stopped.map_err(|error| error.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use astack_graph::Place;

    use super::*;
    use crate::by_hand;

    const PLAYER: &str =
        "[[strip]]\nid = \"song\"\nname = \"S\"\nkind = \"input\"\nplayer = true\n";

    struct Song(by_hand::Played, Players);

    impl Song {
        fn new() -> Self {
            Self(by_hand::Played::with(PLAYER), Players::default())
        }

        fn play(&mut self, play: u64) {
            self.1.play(&mut self.0.controls, "song", play).unwrap();
        }

        fn feed(&mut self, frames: usize, value: f32) {
            let sound = [value, value / 2.0].repeat(frames);
            self.1.feed(&mut self.0.controls, "song", &sound).unwrap();
        }

        fn heard(&self) -> (u64, u64) {
            let heard = self.1.heard(&self.0.controls);
            let [song] = &heard[..] else {
                panic!("{heard:?}")
            };
            assert_eq!(song.strip, "song");
            (song.play, song.frames.unwrap())
        }

        /// How loud the last block is, after some that do not count.
        fn level(&mut self) -> [f64; 2] {
            let strip = self.0.controls.strip("song").unwrap().at(Place::AfterMute);
            self.0.pass(8);
            let _ = self.0.controls.graph.level(strip);
            self.0.pass(1);
            self.0.controls.graph.level(strip)
        }
    }

    #[test]
    fn what_is_fed_is_heard_and_counted() {
        let mut song = Song::new();
        song.play(1);
        song.0.pass(8);
        assert_eq!(song.heard(), (1, 0));
        song.feed(12_800, 0.5);
        let level = song.level();
        assert!((level[0] - 0.5).abs() < 1e-6 && (level[1] - 0.25).abs() < 1e-6);
        assert_eq!(song.heard(), (1, 9 * 128));
        // It is quiet when it has to be, and what was left is never heard.
        song.1.stop(&mut song.0.controls, "song").unwrap();
        assert!(song.1.heard(&song.0.controls).is_empty());
        assert_eq!(song.level(), [0.0; 2]);
        song.play(2);
        assert_eq!(song.heard(), (2, 0));
        song.feed(3840, 0.1);
        song.0.pass(8);
        assert!((song.level()[0] - 0.1).abs() < 1e-6);
        // Nothing counts that is not there.
        song.0.pass(20);
        assert_eq!(song.heard(), (2, 3840));
    }

    #[test]
    fn another_one_goes_on_at_once() {
        let mut song = Song::new();
        song.play(1);
        song.feed(12_800, 0.5);
        song.level();
        song.play(2);
        song.feed(12_800, 0.1);
        assert!((song.level()[0] - 0.1).abs() < 1e-6);
        assert_eq!(song.heard().0, 2);
    }

    #[test]
    fn what_cannot_be_is_told() {
        let mut played = by_hand::Played::new(1);
        let mut players = Players::default();
        assert!(players.play(&mut played.controls, "s1", 1).is_err());
        assert!(players.feed(&mut played.controls, "s1", &[0.0; 2]).is_err());
        assert!(players.stop(&mut played.controls, "nobody").is_err());
        let mut song = Song::new();
        let nobody = song.1.feed(&mut song.0.controls, "song", &[0.0; 2]);
        assert_eq!(nobody.unwrap_err(), "nobody plays there");
    }

    #[test]
    fn one_that_found_no_room_is_lost_and_the_next_one_is_not() {
        let mut song = Song::new();
        song.play(1);
        // As much as there is room for, and then one frame too many.
        song.feed(2 * 96_000, 0.5);
        assert_eq!(song.heard(), (1, 0));
        song.feed(1, 0.5);
        let lost = Playhead {
            strip: "song".into(),
            play: 1,
            frames: None,
        };
        assert_eq!(song.1.heard(&song.0.controls), [lost]);
        // It is quiet, and what comes of it still is no error.
        song.feed(1, 0.5);
        assert_eq!(song.level(), [0.0; 2]);
        song.1.stop(&mut song.0.controls, "song").unwrap();
        song.play(2);
        song.0.pass(8);
        song.feed(12_800, 0.1);
        assert!((song.level()[0] - 0.1).abs() < 1e-6);
        assert_eq!(song.heard().0, 2);
    }
}
