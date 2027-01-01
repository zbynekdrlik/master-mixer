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
        self.call.is(Some(name));
        let answer = call(&mut self.device);
        self.call.is(None);
        answer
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
        self.device.latencies()
    }

    fn close(&mut self) {
        self.in_call("close", D::close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Has something to tell.
    struct Tells;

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
            device: Tells,
            call: Call::default(),
        };
        assert_eq!(watched.poll().callbacks, 7);
        assert_eq!(watched.consumed_frames(), 8);
        assert_eq!(watched.latencies(), Tells.latencies());
        let none = Channels {
            inputs: dstack_asio::Inputs::Exact(Vec::new()),
            outputs: Vec::new(),
        };
        let opened = watched.open("a driver", &none).err();
        assert_eq!(opened, Some(Reason::Failed("a driver".into())));
    }
}
