//! The files that are played, and those that are written.

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

use astack_graph::OutputId;
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use mm_mix::{Channel, Mixer};
use mm_site::{Site, Source, Tap};

/// The recorded sound of a strip.
pub struct Recorded {
    /// The strip that it is for.
    pub strip: String,
    name: String,
    file: WavReader<BufReader<File>>,
    /// What a sample is multiplied by; 1 for those that are fractions already.
    unit: f64,
}

impl Recorded {
    /// Fails for a file that is not what comes into the strip.
    pub fn open(path: &Path, strip: &str, site: &Site) -> Result<Self, Box<dyn Error>> {
        let who = |problem: &dyn std::fmt::Display| format!("{}: {problem}", path.display());
        let Some(strip) = site.strip(strip) else {
            return Err(who(&format_args!("there is no strip {strip}")).into());
        };
        if !matches!(strip.source, Source::Card(_)) {
            return Err(who(&format_args!("strip {} has no input", strip.id)).into());
        }
        let file = WavReader::open(path).map_err(|error| who(&error))?;
        let spec = file.spec();
        let (channels, rate) = (site.channels(strip), site.rate);
        // A recording has two for every place.
        let is_both = (spec.channels, channels) == (2, 1);
        if spec.sample_rate != rate || (usize::from(spec.channels) != channels && !is_both) {
            return Err(who(&format_args!(
                "{} channels at {} Hz, and strip {} has {channels} at {rate}",
                spec.channels, spec.sample_rate, strip.id
            ))
            .into());
        }
        if file.duration() == 0 {
            return Err(who(&"there is no sound in it").into());
        }
        let unit = match spec.sample_format {
            SampleFormat::Float => 1.0,
            SampleFormat::Int => 0.5f64.powi(i32::from(spec.bits_per_sample) - 1),
        };
        let mut recorded = Self {
            strip: strip.id.clone(),
            name: path.display().to_string(),
            file,
            unit,
        };
        if is_both && !recorded.is_same_on_both_sides()? {
            return Err(who(&format_args!(
                "its two sides are not the same, and strip {} has one",
                strip.id
            ))
            .into());
        }
        Ok(recorded)
    }

    /// Of a file with two channels. If so it is at its beginning again.
    fn is_same_on_both_sides(&mut self) -> Result<bool, Box<dyn Error>> {
        for _ in 0..self.frames() {
            if self.sample()?.to_bits() != self.sample()?.to_bits() {
                return Ok(false);
            }
        }
        let back = self.file.seek(0);
        back.map_err(|error| format!("{}: {error}", self.name))?;
        Ok(true)
    }

    pub fn frames(&self) -> u64 {
        self.file.duration().into()
    }

    /// The next one; behind the end there is silence.
    fn sample(&mut self) -> Result<f64, String> {
        let sample = match self.file.spec().sample_format {
            SampleFormat::Float => (self.file.samples::<f32>().next()).map(|s| s.map(f64::from)),
            SampleFormat::Int => (self.file.samples::<i32>().next()).map(|s| s.map(f64::from)),
        };
        match sample {
            Some(Ok(sample)) => Ok(sample * self.unit),
            Some(Err(error)) => Err(format!("{}: {error}", self.name)),
            None => Ok(0.0),
        }
    }

    /// The next block.
    pub fn read(&mut self, [left, right]: [&mut [f64]; 2]) -> Result<(), String> {
        let is_stereo = self.file.spec().channels == 2;
        for (left, right) in left.iter_mut().zip(right) {
            *left = self.sample()?;
            *right = if is_stereo { self.sample()? } else { *left };
        }
        Ok(())
    }
}

type Writer = WavWriter<BufWriter<File>>;

/// Files of one channel, as the comparison of two mixes wants them.
pub struct Written {
    channels: Vec<(Channel, Writer)>,
    pilot: Vec<Writer>,
    places: Vec<(OutputId, [Writer; 2])>,
}

impl Written {
    pub fn create(
        folder: &Path,
        mixer: &Mixer,
        places: &[Tap],
        rate: u32,
    ) -> Result<Self, Box<dyn Error>> {
        let create = |name: &str| -> Result<Writer, Box<dyn Error>> {
            let spec = WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: SampleFormat::Float,
            };
            let file = File::create_new(folder.join(format!("{name}.wav")))
                .map_err(|error| format!("{name}: {error}"))?;
            Ok(WavWriter::new(BufWriter::new(file), spec)?)
        };
        let of_card = |channel: u16| create(&format!("out-{channel:02}"));
        let channels = mixer.sound.channels.iter();
        let channels = channels.map(|channel| Ok((*channel, of_card(channel.card)?)));
        let pilot = mixer.sound.pilot.iter().flat_map(|pilot| &pilot.card);
        let pilot = pilot.map(|channel| of_card(*channel));
        let places = mixer.sound.places.iter().zip(places).map(|(output, tap)| {
            let name = tap.to_string().replace(' ', "-");
            let sides = [
                create(&format!("{name}.left"))?,
                create(&format!("{name}.right"))?,
            ];
            Ok((*output, sides))
        });
        Ok(Self {
            channels: channels.collect::<Result<_, Box<dyn Error>>>()?,
            pilot: pilot.collect::<Result<_, _>>()?,
            places: places.collect::<Result<_, Box<dyn Error>>>()?,
        })
    }

    /// Writes what the mixer made of a block of `frames`.
    pub fn write(&mut self, mixer: &mut Mixer, frames: usize) -> hound::Result<()> {
        let mut block = vec![0.0; frames];
        for (channel, file) in &mut self.channels {
            channel.read(&mixer.sound.engine, &mut block);
            append(file, &block)?;
        }
        if let Some(pilot) = &mut mixer.sound.pilot {
            pilot.play(&mut block);
            self.pilot
                .iter_mut()
                .try_for_each(|file| append(file, &block))?;
        }
        for (output, files) in &mut self.places {
            for (file, side) in files
                .iter_mut()
                .zip(mixer.sound.engine.output(*output, frames))
            {
                append(file, side)?;
            }
        }
        Ok(())
    }

    pub fn finish(self) -> hound::Result<()> {
        let places = self.places.into_iter().flat_map(|(_, files)| files);
        let channels = self.channels.into_iter().map(|(_, file)| file);
        (channels.chain(self.pilot).chain(places)).try_for_each(WavWriter::finalize)
    }
}

fn append(file: &mut Writer, sound: &[f64]) -> hound::Result<()> {
    sound
        .iter()
        .try_for_each(|sample| file.write_sample(*sample as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_not_written_to_its_end_is_told() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("sound.wav");
        drop(File::create(&path)?);
        let spec = WavSpec {
            channels: 1,
            sample_rate: 96_000,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        // So little goes to the file at the end only, and this one cannot be written.
        let mut file = WavWriter::new(BufWriter::new(File::open(&path)?), spec)?;
        append(&mut file, &[0.5])?;
        let written = Written {
            channels: Vec::new(),
            pilot: vec![file],
            places: Vec::new(),
        };
        assert!(written.finish().is_err());
        Ok(())
    }
}
