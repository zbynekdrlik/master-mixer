//! What somebody moves.

use mm_site::Site;
use serde::{Deserialize, Serialize};

use crate::{DeviceSettings, Settings};

/// One thing that is set anew.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub strip: String,
    pub what: What,
}

/// The same as in [`StripSettings`](crate::StripSettings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    TrimDb(f64),
    Pan(f64),
    FaderDb(Option<f64>),
    Muted(bool),
    Device { id: String, set: DeviceSettings },
}

impl Settings {
    /// Makes all these changes, or none when one of them cannot be. They are made
    /// in their order, so the last one for the same thing counts.
    ///
    /// # Errors
    ///
    /// Says what is wrong, as [`problems`](Self::problems).
    pub fn change(&mut self, site: &Site, changes: &[Change]) -> Result<(), Vec<String>> {
        let mut next = self.clone();
        let refused = changes.iter().filter_map(|change| next.make(change));
        let mut problems: Vec<String> = refused.collect();
        problems.extend(next.problems(site));
        if problems.is_empty() {
            *self = next;
            return Ok(());
        }
        Err(problems)
    }

    /// Or says why not.
    fn make(&mut self, Change { strip, what }: &Change) -> Option<String> {
        let Some(settings) = self.strips.get_mut(strip) else {
            return Some(format!("there is no strip {strip}"));
        };
        match what {
            What::TrimDb(db) => settings.trim_db = *db,
            What::Pan(pan) => settings.pan = *pan,
            What::FaderDb(db) => settings.fader_db = *db,
            What::Muted(is_muted) => settings.muted = *is_muted,
            What::Device { id, set } => match settings.devices.get_mut(id) {
                Some(device) => *device = set.clone(),
                None => return Some(format!("strip {strip} has no device {id}")),
            },
        }
        None
    }
}
