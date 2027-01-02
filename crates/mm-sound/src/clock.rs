//! A clock in the place of a card: it calls for the sound as a card does, and nobody
//! hears it. With it the mixer runs on any computer.

use std::iter::repeat_n;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dstack_asio::{
    BlockSizes, Channels, Counters, Device, DeviceEvents, Engine, Inputs, Opened, Reason, Sample,
    Started,
};

pub(crate) struct Clock {
    rate: u32,
    block: u32,
    hears: f32,
    opens: Duration,
    running: Option<Running>,
}

struct Running {
    stop: Arc<AtomicBool>,
    counters: Arc<Counters>,
    thread: JoinHandle<()>,
}

impl Clock {
    pub fn new(rate: u32, block: usize, hears: f32, opens: Duration) -> Self {
        Self {
            rate,
            block: block as u32,
            hears,
            opens,
            running: None,
        }
    }
}

impl Device for Clock {
    fn open(&mut self, _driver: &str, channels: &Channels) -> Result<Opened, Reason> {
        let Inputs::Exact(inputs) = &channels.inputs else {
            return Err(Reason::Refused(
                "a clock has the inputs it is asked for".into(),
            ));
        };
        std::thread::sleep(self.opens);
        let offers = BlockSizes::only(self.block as i32);
        let count = |channels: &[u32]| channels.iter().max().map_or(0, |last| last + 1);
        Ok(Opened {
            rate: self.rate.into(),
            buffer_frames: offers.admit(channels.block_frames)?,
            offers,
            driver_inputs: count(inputs),
            driver_outputs: count(&channels.outputs),
            inputs: inputs.clone(),
            outputs: channels.outputs.clone(),
            input_sample: Some(Sample::Float32),
            output_sample: Sample::Float32,
        })
    }

    fn start(&mut self, mut engine: Engine) -> Result<Started, Reason> {
        let stop = Arc::new(AtomicBool::new(false));
        let counters = engine.counters();
        let block = Duration::from_secs_f64(f64::from(self.block) / f64::from(self.rate));
        let half = self.rate as usize / 2000;
        let sides = [self.hears, -self.hears].into_iter();
        let mut wave = sides.flat_map(move |side| repeat_n(side, half)).cycle();
        let mut heard: Vec<u8> = Vec::new();
        let is_stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("clock".into());
        let thread = thread.spawn(move || {
            let began = Instant::now();
            let mut due = Duration::ZERO;
            while !is_stopped.load(Ordering::Relaxed) {
                std::thread::sleep(due.saturating_sub(began.elapsed()));
                // As with a card, a block that was not there in time is lost. None calls
                // more often afterwards.
                let late = began.elapsed().saturating_sub(due).as_nanos();
                let lost = u32::try_from(late / block.as_nanos()).unwrap_or(u32::MAX);
                due += block + block * lost;
                engine.note_callback(began.elapsed().as_nanos() as i64);
                heard.clear();
                let samples = wave.by_ref().take(engine.frames());
                heard.extend(samples.flat_map(f32::to_le_bytes));
                (0..engine.inputs()).for_each(|nth| engine.decode_input(nth, &heard));
                engine.run();
            }
        });
        self.running = Some(Running {
            stop,
            counters,
            thread: thread.map_err(|error| Reason::Failed(error.to_string()))?,
        });
        Ok(self.latencies())
    }

    fn poll(&mut self) -> DeviceEvents {
        let Some(Running { counters, .. }) = &self.running else {
            return DeviceEvents::default();
        };
        DeviceEvents {
            callbacks: counters.callbacks(),
            callback_gap_max_ns: counters.take_gap_max_ns(),
            late_callbacks: counters.late(),
            faults: counters.faults(),
            ..DeviceEvents::default()
        }
    }

    fn consumed_frames(&self) -> u64 {
        (self.running.as_ref()).map_or(0, |running| running.counters.consumed())
    }

    fn latencies(&self) -> Started {
        Started {
            input_latency_frames: self.block,
            output_latency_frames: self.block,
        }
    }

    fn close(&mut self) {
        if let Some(Running { stop, thread, .. }) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            // A panic in it was caught, counted and told.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::sync::Mutex;

    use dstack_asio::{Block, Process};

    use super::*;

    /// Keeps what it hears, is once much too slow, and breaks at its last block.
    struct Hears {
        heard: Arc<Mutex<Vec<f64>>>,
        breaks_at: usize,
    }

    impl Process for Hears {
        fn process(&mut self, block: &mut Block<'_>) {
            let mut heard = self.heard.lock().unwrap_or_else(|heard| heard.into_inner());
            heard.extend(block.input(1));
            let blocks = heard.len() / 128;
            if blocks == 3 {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(blocks < self.breaks_at, "it breaks");
        }
    }

    fn channels() -> Channels {
        Channels {
            inputs: Inputs::Exact(vec![3, 1]),
            outputs: vec![4, 0],
            block_frames: Some(128),
        }
    }

    fn until(mut is_so: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !is_so() {
            assert!(Instant::now() < until, "it never was so");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn it_calls_as_a_card_does_until_it_is_closed() {
        let mut clock = Clock::new(96_000, 128, 0.5, Duration::ZERO);
        let opened = clock.open("clock", &channels()).unwrap();
        assert_eq!((opened.driver_inputs, opened.driver_outputs), (4, 5));
        assert_eq!((opened.rate, opened.buffer_frames), (96_000.0, 128));
        let other = Channels {
            block_frames: Some(64),
            ..channels()
        };
        assert!(clock.open("clock", &other).is_err(), "it has only its own");
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hears = Hears {
            heard: Arc::clone(&heard),
            breaks_at: usize::MAX,
        };
        assert_eq!(clock.poll().callbacks, 0);
        let started = clock.start(Engine::new(Box::new(hears), &opened)).unwrap();
        assert_eq!(started, clock.latencies());
        assert_eq!(started.input_latency_frames, 128);
        until(|| clock.poll().callbacks > 20);
        let events = clock.poll();
        assert!(
            events.late_callbacks >= 1 && events.faults == 0,
            "{events:?}"
        );
        until(|| clock.poll().callback_gap_max_ns > 0);
        assert!(clock.consumed_frames() >= 20 * 128);
        clock.close();
        let wave = [[0.5; 48], [-0.5; 48]].concat();
        let blocks = heard.lock().unwrap().len();
        let is_wave = |(nth, sample): (usize, &f64)| (sample - wave[nth % 96]).abs() < 1e-9;
        assert!(heard.lock().unwrap().iter().enumerate().all(is_wave));
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(heard.lock().unwrap().len(), blocks, "it is closed");
    }

    #[test]
    fn what_was_missed_is_not_made_up_for() {
        let mut clock = Clock::new(96_000, 128, 0.5, Duration::ZERO);
        let opened = clock.open("clock", &channels()).unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hears = Hears {
            heard: Arc::clone(&heard),
            breaks_at: usize::MAX,
        };
        let began = Instant::now();
        clock.start(Engine::new(Box::new(hears), &opened)).unwrap();
        until(|| heard.lock().unwrap().len() > 30 * 128);
        clock.close();
        // It stood for 20 ms at the third one, which are 15 blocks.
        let blocks = heard.lock().unwrap().len() / 128;
        let due = began.elapsed().as_secs_f64() * 750.0;
        assert!((blocks as f64) < due - 10.0, "{blocks} {due}");
    }

    #[test]
    fn a_break_in_the_sound_is_told() {
        let mut clock = Clock::new(96_000, 128, 0.5, Duration::ZERO);
        let opened = clock.open("clock", &channels()).unwrap();
        let hears = Hears {
            heard: Arc::default(),
            breaks_at: 2,
        };
        clock.start(Engine::new(Box::new(hears), &opened)).unwrap();
        until(|| clock.poll().faults == 1);
    }
}
