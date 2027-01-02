//! Where the mixer is.

use std::net::IpAddr;
use std::time::Duration;

use serde::Deserialize;

/// The mixer's own file, as its installer looks for the port too.
pub const FILE: &str = "site/computer.toml";

/// Off is answered when the sound has ended, and that waits for the plug-ins.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Place {
    port: u16,
}

/// Why it is not switched.
#[derive(Debug)]
pub enum SwitchError {
    /// What the mixer itself says.
    Refused(String),
    /// It does not answer.
    Gone(ureq::Error),
}

impl std::fmt::Display for SwitchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(why) => f.write_str(why),
            Self::Gone(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SwitchError {}

impl From<ureq::Error> for SwitchError {
    fn from(error: ureq::Error) -> Self {
        Self::Gone(error)
    }
}

impl Place {
    /// # Errors
    ///
    /// Fails when the text is no TOML or has no port.
    pub fn parse(computer: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(computer)
    }

    /// The page on this computer.
    #[must_use]
    pub fn here(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    #[must_use]
    pub fn status(&self) -> String {
        format!("{}api/status", self.here())
    }

    /// The page for the other computers of the network, where this one is at `address`.
    #[must_use]
    pub fn everywhere(&self, address: Option<IpAddr>) -> String {
        match address {
            Some(address) => format!("http://{address}:{}/", self.port),
            None => self.here(),
        }
    }

    /// The mixer lets a program on its own computer do that without a key.
    ///
    /// # Errors
    ///
    /// Says why it is not switched.
    pub fn switch(&self, on: bool) -> Result<(), SwitchError> {
        let config = ureq::Agent::config_builder().timeout_global(Some(PATIENCE));
        // A proxy of the system would not know this computer, and why it is refused is in the answer.
        let config = config.proxy(None).http_status_as_error(false).build();
        let what = if on { "on" } else { "off" };
        let agent = ureq::Agent::new_with_config(config);
        let mut answer = agent
            .post(format!("{}api/{what}", self.here()))
            .send_empty()?;
        if answer.status().is_success() {
            return Ok(());
        }
        Err(SwitchError::Refused(answer.body_mut().read_to_string()?))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn the_page_is_at_the_port_of_the_computer_s_file() {
        let text = "port = 9000\ncard = { asio = \"A\" }\n[plugins]\na = 'b'\n";
        let place = Place::parse(text).unwrap();
        assert_eq!(place.here(), "http://127.0.0.1:9000/");
        assert_eq!(place.status(), "http://127.0.0.1:9000/api/status");
        let address = IpAddr::from([192, 0, 2, 7]);
        assert_eq!(place.everywhere(Some(address)), "http://192.0.2.7:9000/");
        assert_eq!(place.everywhere(None), place.here());
        Place::parse("card = { asio = \"A\" }").unwrap_err();
    }

    /// Answers once, and gives what was asked for.
    fn mixer(answer: &'static str) -> (Place, std::thread::JoinHandle<String>) {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = door.local_addr().unwrap().port();
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = door.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let first = lines.next().unwrap().unwrap();
            while !lines.next().unwrap().unwrap().is_empty() {}
            stream.write_all(answer.as_bytes()).unwrap();
            first
        });
        (Place { port }, asked)
    }

    #[test]
    fn it_is_switched_or_says_why_not() {
        for (on, line) in [(true, "POST /api/on "), (false, "POST /api/off ")] {
            let (place, asked) = mixer("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            place.switch(on).unwrap();
            assert!(asked.join().unwrap().starts_with(line));
        }
        let no = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 11\r\n\r\nno set here";
        let (place, asked) = mixer(no);
        assert_eq!(place.switch(true).unwrap_err().to_string(), "no set here");
        asked.join().unwrap();
        let gone = place.switch(true).unwrap_err();
        assert!(matches!(gone, SwitchError::Gone(_)), "{gone}");
    }
}
