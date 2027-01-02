//! A driver may stay in a call for ever, and then its thread tells nothing any more.
//! So somebody else can see in which call it is, and since when.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dstack_asio::{Channels, Device, DeviceEvents, Engine, Opened, Reason, Started};

/// The call in which a driver is.
#[derive(Clone, Default)]
pub(crate) struct Call(Arc<Mutex<Option<(&'static str, Instant)>>>);

impl Call {
    /// The call that takes so long already.
    pub fn hangs(&self, long: Duration) -> Option<&'static str> {
        let (name, since) = (*self.0.lock().unwrap_or_else(PoisonError::into_inner))?;
        (since.elapsed() >= long).then_some(name)
    }

    fn within<T>(&self, name: &'static str, call: impl FnOnce() -> T) -> T {
        self.is(Some(name));
        let answer = call();
        self.is(None);
        answer
    }

    fn is(&self, call: Option<&'static str>) {
        let call = call.map(|name| (name, Instant::now()));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = call;
    }
}

pub(crate) struct Watched<D> {
    pub device: D,
    pub call: Call,
}

impl<D: Device> Watched<D> {
    fn in_call<T>(&mut self, name: &'static str, call: impl FnOnce(&mut D) -> T) -> T {
        self.call.within(name, || call(&mut self.device))
    }
}

impl<D: Device> Device for Watched<D> {
    fn open(&mut self, driver: &str, channels: &Channels) -> Result<Opened, Reason> {
        self.in_call("open", |device| device.open(driver, channels))
    }

    fn start(&mut self, engine: Engine) -> Result<Started, Reason> {
        self.in_call("start", |device| device.start(engine))
    }

    fn poll(&mut self) -> DeviceEvents {
        self.in_call("poll", D::poll)
    }

    fn consumed_frames(&self) -> u64 {
        self.device.consumed_frames()
    }

    fn latencies(&self) -> Started {
        self.call.within("latencies", || self.device.latencies())
    }

    fn close(&mut self) {
        self.in_call("close", D::close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Has something to tell. It is asked for its latencies until the other end of this
    /// is gone.
    struct Tells(Option<std::sync::mpsc::Receiver<()>>);

    impl Device for Tells {
        fn open(&mut self, driver: &str, _: &Channels) -> Result<Opened, Reason> {
            Err(Reason::Failed(driver.to_owned()))
        }

        fn start(&mut self, _: Engine) -> Result<Started, Reason> {
            Err(Reason::Stalled)
        }

        fn poll(&mut self) -> DeviceEvents {
            DeviceEvents {
                callbacks: 7,
                ..DeviceEvents::default()
            }
        }

        fn consumed_frames(&self) -> u64 {
            8
        }

        fn latencies(&self) -> Started {
            let _ = self.0.as_ref().map(std::sync::mpsc::Receiver::recv);
            Started {
                input_latency_frames: 1,
                output_latency_frames: 2,
            }
        }

        fn close(&mut self) {}
    }

    #[test]
    fn what_a_driver_tells_goes_through() {
        let mut watched = Watched {
            device: Tells(None),
            call: Call::default(),
        };
        assert_eq!(watched.poll().callbacks, 7);
        assert_eq!(watched.consumed_frames(), 8);
        assert_eq!(watched.latencies(), Tells(None).latencies());
        let none = Channels {
            inputs: dstack_asio::Inputs::Exact(Vec::new()),
            outputs: Vec::new(),
            block_frames: None,
        };
        let opened = watched.open("a driver", &none).err();
        assert_eq!(opened, Some(Reason::Failed("a driver".into())));
    }

    #[test]
    fn a_driver_that_hangs_while_it_is_asked_is_seen() {
        let (comes, waits) = std::sync::mpsc::channel();
        let call = Call::default();
        let watched = Watched {
            device: Tells(Some(waits)),
            call: call.clone(),
        };
        let asks = std::thread::spawn(move || watched.latencies());
        let end = Instant::now() + Duration::from_secs(10);
        while call.hangs(Duration::from_millis(20)) != Some("latencies") {
            assert!(Instant::now() < end, "nobody sees it");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(comes);
        drop(asks.join());
        assert_eq!(call.hangs(Duration::ZERO), None);
    }
}
