//! The thread that has the card.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use dstack_asio::{Channels, Device, MakeProcess, Runner, Status};
use mm_site::Site;

use crate::clock::Clock;
use crate::hall::{Cables, Curtain, Hall, Home};
use crate::watched::{Call, Watched};
use crate::wire::Card;

/// How long the driver may take to release the card at the end.
const ENDS: Duration = Duration::from_secs(2);
const LOOKS: u32 = 200;
/// How long it is waited at most until the outputs are closed. It takes 10 ms, and where
/// nothing is played they never do.
const CLOSES: Duration = Duration::from_millis(200);

/// The card, until it is dropped.
pub(crate) struct Played {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    call: Call,
    pub curtain: Curtain,
    thread: JoinHandle<()>,
}

impl Played {
    /// Opens the card, again and again until it stands.
    pub fn start(card: Card, site: &Site, cables: Cables, home: Home) -> io::Result<Self> {
        let site = site.clone();
        let (rate, block) = (site.rate, site.block);
        let channels = cables.channels.clone();
        let curtain = Curtain::default();
        let falls = curtain.clone();
        let make: MakeProcess = Box::new(move |opened| {
            let hall = Hall::leave(&home, &cables, &site, opened, &falls)?;
            Ok(Box::new(hall))
        });
        match card {
            Card::Asio(driver) => Self::of(asio, driver, channels, make, curtain),
            Card::Clock { hears, opens_ms } => {
                let opens = Duration::from_millis(opens_ms.into());
                let clock = move || Clock::new(rate, block, hears, opens);
                Self::of(clock, "clock".into(), channels, make, curtain)
            }
        }
    }

    /// A device lives and ends on the thread that made it.
    fn of<D: Device>(
        device: impl FnOnce() -> D + Send + 'static,
        driver: String,
        channels: Channels,
        make: MakeProcess,
        curtain: Curtain,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let call = Call::default();
        let (until, calls) = (Arc::clone(&stop), call.clone());
        let (told, status) = mpsc::channel();
        let thread = std::thread::Builder::new().name("card".into());
        let thread = thread.spawn(move || {
            let device = Watched {
                device: device(),
                call: calls,
            };
            let runner = Runner::new(device, &driver, channels, make);
            // Who asked waits for it.
            let _ = told.send(runner.status());
            runner.run(&until);
        })?;
        Ok(Self {
            stop,
            status: status.recv().map_err(io::Error::other)?,
            call,
            curtain,
            thread,
        })
    }

    pub fn status(&self) -> Status {
        (self.status.lock().unwrap_or_else(PoisonError::into_inner)).clone()
    }

    /// The call from which the driver does not come back for so long already.
    pub fn hangs(&self, long: Duration) -> Option<&'static str> {
        self.call.hangs(long)
    }
}

#[cfg(windows)]
fn asio() -> impl Device {
    dstack_asio::win::WinDevice::new()
}

#[cfg(not(windows))]
fn asio() -> impl Device {
    dstack_asio::Unsupported
}

impl Drop for Played {
    /// Closes the outputs, and then waits until the card is released. A driver that hangs
    /// never does that, and ends with the process.
    fn drop(&mut self) {
        self.curtain.close();
        is_so_within(CLOSES, || self.curtain.is_closed());
        self.stop.store(true, Ordering::Relaxed);
        if !is_so_within(ENDS, || self.thread.is_finished()) {
            tracing::error!("the driver does not release the card");
        }
    }
}

fn is_so_within(long: Duration, is_so: impl Fn() -> bool) -> bool {
    (0..LOOKS).any(|_| {
        let is_so = is_so();
        if !is_so {
            std::thread::sleep(long / LOOKS);
        }
        is_so
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    use dstack_asio::{DeviceEvents, Engine, Inputs, Opened, Reason, Started};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    use super::*;

    /// Its driver comes back from a call when the first ends, and releases the card
    /// slowly.
    struct Hangs(mpsc::Receiver<()>, Arc<AtomicBool>);

    impl Drop for Hangs {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(50));
            self.1.store(true, Ordering::Relaxed);
        }
    }

    impl Device for Hangs {
        fn open(&mut self, _: &str, _: &Channels) -> Result<Opened, Reason> {
            let _ = self.0.recv();
            Err(Reason::Busy("it is late".into()))
        }

        fn start(&mut self, _: Engine) -> Result<Started, Reason> {
            Err(Reason::WindowsOnly)
        }

        fn poll(&mut self) -> DeviceEvents {
            DeviceEvents::default()
        }

        fn consumed_frames(&self) -> u64 {
            0
        }

        fn latencies(&self) -> Started {
            Started::default()
        }

        fn close(&mut self) {}
    }

    /// Counts what is told as an error while this is done.
    fn errors(what: impl FnOnce()) -> usize {
        struct Errors(Arc<AtomicUsize>);
        impl Subscriber for Errors {
            fn enabled(&self, of: &Metadata<'_>) -> bool {
                *of.level() == Level::ERROR
            }
            fn new_span(&self, _: &Attributes<'_>) -> Id {
                Id::from_u64(1)
            }
            fn record(&self, _: &Id, _: &Record<'_>) {}
            fn record_follows_from(&self, _: &Id, _: &Id) {}
            fn event(&self, _: &Event<'_>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
            fn enter(&self, _: &Id) {}
            fn exit(&self, _: &Id) {}
        }
        let all = Arc::new(AtomicUsize::new(0));
        tracing::subscriber::with_default(Errors(Arc::clone(&all)), what);
        all.load(Ordering::Relaxed)
    }

    /// And whether the card was released.
    fn played(comes: mpsc::Receiver<()>) -> (Played, Arc<AtomicBool>) {
        let channels = Channels {
            inputs: Inputs::Exact(Vec::new()),
            outputs: vec![0],
        };
        let make: MakeProcess = Box::new(|_| Err("nothing is played".into()));
        let released = Arc::new(AtomicBool::new(false));
        let device = Hangs(comes, Arc::clone(&released));
        let played = Played::of(
            move || device,
            "test".into(),
            channels,
            make,
            Curtain::default(),
        );
        (played.unwrap(), released)
    }

    #[test]
    fn a_driver_that_hangs_is_seen_and_not_waited_for() {
        let (comes, back) = mpsc::channel();
        let (played, released) = played(back);
        let end = Instant::now() + Duration::from_secs(20);
        let long = Duration::from_millis(50);
        while played.hangs(long) != Some("open") {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(played.hangs(Duration::from_secs(60)), None);
        let began = Instant::now();
        assert_eq!(errors(|| drop(played)), 1);
        assert!(began.elapsed() < 2 * ENDS);
        assert!(!released.load(Ordering::Relaxed));
        drop(comes);
    }

    #[test]
    fn a_driver_that_comes_back_is_no_trouble() {
        let (comes, back) = mpsc::channel();
        let (played, released) = played(back);
        drop(comes);
        let end = Instant::now() + Duration::from_secs(20);
        while played.status().reason.is_none() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        // It waits before it opens the card again, and that is no call.
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(played.hangs(Duration::ZERO), None);
        let began = Instant::now();
        assert_eq!(errors(|| drop(played)), 0);
        assert!(began.elapsed() < ENDS / 2);
        assert!(released.load(Ordering::Relaxed), "it was not waited for");
    }
}
