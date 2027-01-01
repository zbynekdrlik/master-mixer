//! A clock in the place of a card: it calls for the sound as a card does, and nobody
//! hears it. With it the mixer runs on any computer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dstack_asio::{
    Channels, Counters, Device, DeviceEvents, Engine, Inputs, Opened, Reason, Sample, Started,
};

pub(crate) struct Clock {
    rate: u32,
    block: u32,
    hears: f32,
    running: Option<Running>,
}

struct Running {
    stop: Arc<AtomicBool>,
    counters: Arc<Counters>,
    thread: JoinHandle<()>,
}

impl Clock {
    pub fn new(rate: u32, block: usize, hears: f32) -> Self {
        Self {
            rate,
            block: block as u32,
            hears,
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
        let count = |channels: &[u32]| channels.iter().max().map_or(0, |last| last + 1);
        Ok(Opened {
            rate: self.rate.into(),
            buffer_frames: self.block,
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
        let (hears, half) = (self.hears, self.rate / 2000);
        let mut frame = 0;
        let block_frames = self.block;
        let mut heard: Vec<u8> = Vec::new();
        let is_stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("clock".into());
        let thread = thread.spawn(move || {
            let began = Instant::now();
            let mut due = Duration::ZERO;
            while !is_stopped.load(Ordering::Relaxed) {
                std::thread::sleep(due.saturating_sub(began.elapsed()));
                due += block;
                engine.note_callback(began.elapsed().as_nanos() as i64);
                heard.clear();
                for _ in 0..block_frames {
                    let is_up = frame % (2 * half) < half;
                    frame = (frame + 1) % (2 * half);
                    heard.extend(if is_up { hears } else { -hears }.to_le_bytes());
                }
                (0..engine.inputs()).for_each(|nth| engine.decode_input(nth, &heard));
                engine.run();
            }
        });
        self.running = Some(Running {
            stop,
            counters,
            thread: thread.map_err(|error| Reason::Failed(error.to_string()))?,
        });
        Ok(Started::default())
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
        Started::default()
    }

    fn close(&mut self) {
        if let Some(Running { stop, thread, .. }) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            // A panic in it was caught, counted and told.
            let _ = thread.join();
        }
    }
}
