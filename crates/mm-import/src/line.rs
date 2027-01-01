//! The devices of a track as one line that the sound goes through.

use mm_set::{Chain, Device, Kind};

use crate::live;

/// What stands in the line.
#[derive(Clone, Copy, Debug)]
pub enum Item<'a> {
    /// A change of the level, as a factor.
    Gain(f64),
    /// A device, which may be off.
    Device(&'a Device),
}

/// A pan this close to the centre is there: a hand or a mouse left it, and it
/// changes the level by less than 0.01 dB.
const CENTRE: f64 = 0.001;

/// Live's word for the Utility.
const UTILITY: &str = "StereoGain";

/// Refuses what the set has besides what is taken over.
pub fn nothing_besides(besides: &[String]) -> Result<(), String> {
    if besides.is_empty() {
        Ok(())
    } else {
        Err(besides.join(", "))
    }
}

/// Lays the devices out in a line: a rack of one chain becomes what is in it,
/// and chains beside each other that only change the level become one change.
pub fn line(devices: &[Device], mono: bool) -> Result<Vec<Item<'_>>, String> {
    let mut items = Vec::new();
    for device in devices {
        match &device.kind {
            Kind::Own { tag, values } if tag == UTILITY => {
                if device.on {
                    nothing_besides(&device.besides)?;
                    let gain = live::utility(values, mono)
                        .map_err(|problem| format!("Utility {:?}: {problem}", device.label))?;
                    items.push(Item::Gain(gain));
                }
            }
            Kind::Rack(chains) => {
                if device.on {
                    nothing_besides(&device.besides)?;
                    items.extend(rack(chains, mono)?);
                }
            }
            Kind::Plugin(_) | Kind::Own { .. } => items.push(Item::Device(device)),
        }
    }
    Ok(items)
}

fn rack(chains: &[Chain], mono: bool) -> Result<Vec<Item<'_>>, String> {
    let heard: Vec<&Chain> = chains.iter().filter(|chain| chain.heard).collect();
    match heard[..] {
        [] => Err("a rack without a chain that is heard, which is silence".to_owned()),
        [only] => chain(only, mono),
        _ => {
            let mut sum = 0.0;
            for beside in heard {
                sum += gains_only(&chain(beside, mono)?).ok_or_else(|| {
                    format!(
                        "chain {:?} has devices and plays beside another one",
                        beside.name
                    )
                })?;
            }
            Ok(vec![Item::Gain(sum)])
        }
    }
}

fn chain(chain: &Chain, mono: bool) -> Result<Vec<Item<'_>>, String> {
    nothing_besides(&chain.besides)
        .map_err(|problem| format!("chain {:?}: {problem}", chain.name))?;
    if chain.pan.abs() > CENTRE {
        return Err(format!("chain {:?} has a pan of {}", chain.name, chain.pan));
    }
    let level = chain.level_db.map_or(0.0, |db| 10.0_f64.powf(db / 20.0));
    let mut items = line(&chain.devices, mono)?;
    items.push(Item::Gain(level));
    Ok(items)
}

/// The gains together, when there is nothing else that is on.
fn gains_only(items: &[Item]) -> Option<f64> {
    items.iter().try_fold(1.0, |all, item| match item {
        Item::Gain(gain) => Some(all * gain),
        Item::Device(device) => (!device.on).then_some(all),
    })
}
