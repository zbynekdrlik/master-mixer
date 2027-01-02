//! The folder in which a mixer is installed:
//!
//! - `site/computer.toml`: what is so on this computer, see [`Computer`];
//! - `site/hall.toml`: the set-up file, and `site/keys.json`: the keys of those that are
//!   let in;
//! - `site/machine.json`: what the computer is called in the rig. It is a file of its own, as
//!   `computer.toml` takes no word that it does not know, and an update may be taken back;
//! - `data`: the settings, and whether it is switched on;
//! - `logs`.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use mm_sound::Card;
use serde::Deserialize;

use crate::{MixerError, Setup};

/// Where a mixer finds everything, and where it is found itself.
#[derive(Clone, Debug)]
pub struct Installed {
    pub setup: Setup,
    /// The file with the keys.
    pub keys: PathBuf,
    /// Where surfaces are answered.
    pub listen: SocketAddr,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Computer {
    port: u16,
    /// `{ asio = "the name of its driver" }`, as the driver is described in the registry.
    /// Without a card it is `{ clock = { hears = 0.0 } }`.
    card: Card,
    /// Where each plug-in is installed, by the name it has in the set-up file.
    #[serde(default)]
    plugins: BTreeMap<String, PathBuf>,
}

/// The logs are there also when nothing else is.
#[must_use]
pub fn logs(root: &Path) -> PathBuf {
    root.join("logs")
}

impl Installed {
    /// `program` is this one: it is the sound and the plug-ins too.
    ///
    /// # Errors
    ///
    /// Fails without a `computer.toml` that says what it has to say.
    pub fn read(root: &Path, program: PathBuf) -> Result<Self, MixerError> {
        let (site, data) = (root.join("site"), root.join("data"));
        let file = site.join("computer.toml");
        let text = std::fs::read_to_string(&file)
            .map_err(|error| MixerError::File(file.clone(), error))?;
        let Computer {
            port,
            card,
            plugins,
        } = toml::from_str(&text).map_err(|error| MixerError::Computer(file, error))?;
        Ok(Self {
            setup: Setup {
                program,
                set_up: site.join("hall.toml"),
                settings: data.join("settings.json"),
                on: data.join("on.json"),
                plugins: plugins.into_iter().collect(),
                card,
                machine: site.join("machine.json"),
                log: Some(logs(root)),
            },
            keys: site.join("keys.json"),
            listen: (Ipv4Addr::UNSPECIFIED, port).into(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Installed, MixerError> {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("site")).unwrap();
        std::fs::write(root.path().join("site/computer.toml"), text).unwrap();
        Installed::read(root.path(), "mm-mixer".into())
    }

    #[test]
    fn a_computer_says_what_it_has() {
        let installed = read(
            "port = 8123\n\
             card = { asio = \"A card\" }\n\
             [plugins]\n\
             \"An EQ 4\" = 'C:\\plug-ins\\eq.vst3'\n",
        );
        let Installed { setup, listen, .. } = installed.unwrap();
        assert_eq!(listen, "0.0.0.0:8123".parse().unwrap());
        assert_eq!(setup.card, Card::Asio("A card".into()));
        let plugin = ("An EQ 4".to_owned(), r"C:\plug-ins\eq.vst3".into());
        assert_eq!(setup.plugins, [plugin]);
        let clock = read("port = 1\ncard = { clock = { hears = 0.5 } }\n").unwrap();
        assert_eq!(
            clock.setup.card,
            Card::Clock {
                hears: 0.5,
                opens_ms: 0
            }
        );
        assert_eq!(clock.setup.plugins, []);
    }

    #[test]
    fn what_it_does_not_say_is_told() {
        for (text, wanted) in [
            ("port = 1\n", "missing field `card`"),
            (
                "port = 1\ncrad = 1\ncard = { asio = \"A\" }\n",
                "unknown field `crad`",
            ),
        ] {
            let why = read(text).unwrap_err().to_string();
            assert!(why.contains("computer.toml: "), "{why}");
            assert!(why.contains(wanted), "{why}");
        }
        let none = Installed::read(Path::new("nowhere"), "mm-mixer".into());
        assert!(matches!(none, Err(MixerError::File(..))));
    }
}
