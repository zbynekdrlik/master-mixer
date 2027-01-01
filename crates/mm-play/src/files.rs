//! The files that are played, and those that are written.

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

use astack_graph::{Engine, OutputId};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use mm_mix::{Channel, Mixer};
use mm_site::{Site, Source, Tap};

/// The recorded sound of a strip.
pub struct Recorded {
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
        let needed = (site.channels(strip), site.rate);
        if (usize::from(spec.channels), spec.sample_rate) != needed {
            let (channels, rate) = needed;
            return Err(who(&format_args!(
                "{} channels at {} Hz, and strip {} has {channels} at {rate}",
                spec.channels, spec.sample_rate, strip.id
            ))
            .into());
        }
        let unit = match spec.sample_format {
            SampleFormat::Float => 1.0,
            SampleFormat::Int => 0.5f64.powi(i32::from(spec.bits_per_sample) - 1),
        };
        Ok(Self { file, unit })
    }

    pub fn frames(&self) -> u64 {
        self.file.duration().into()
    }

    fn sample(&mut self) -> Option<hound::Result<f64>> {
        let sample = match self.file.spec().sample_format {
            SampleFormat::Float => self.file.samples::<f32>().next()?.map(f64::from),
            SampleFormat::Int => self.file.samples::<i32>().next()?.map(f64::from),
        };
        Some(sample.map(|sample| sample * self.unit))
    }

    /// The next block; behind the end it is silent.
    pub fn read(&mut self, [left, right]: [&mut [f64]; 2]) -> hound::Result<()> {
        let is_stereo = self.file.spec().channels == 2;
        for (left, right) in left.iter_mut().zip(right) {
            *left = self.sample().transpose()?.unwrap_or(0.0);
            *right = if is_stereo {
                self.sample().transpose()?.unwrap_or(0.0)
            } else {
                *left
            };
        }
        Ok(())
    }
}

type Writer = WavWriter<BufWriter<File>>;

/// Files of one channel, as the comparison of two mixes wants them.
pub struct Written {
    channels: Vec<(Channel, Writer)>,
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
        let channels = mixer.channels.iter();
        let channels = channels.map(|channel| {
            let file = create(&format!("out-{:02}", channel.card))?;
            Ok((*channel, file))
        });
        let places = mixer.places.iter().zip(places).map(|(output, tap)| {
            let name = tap.to_string().replace(' ', "-");
            let sides = [
                create(&format!("{name}.left"))?,
                create(&format!("{name}.right"))?,
            ];
            Ok((*output, sides))
        });
        Ok(Self {
            channels: channels.collect::<Result<_, Box<dyn Error>>>()?,
            places: places.collect::<Result<_, Box<dyn Error>>>()?,
        })
    }

    /// Writes what the mixer made of a block of `frames`.
    pub fn write(&mut self, engine: &Engine, frames: usize) -> hound::Result<()> {
        let mut block = vec![0.0; frames];
        for (channel, file) in &mut self.channels {
            channel.read(engine, &mut block);
            append(file, &block)?;
        }
        for (output, files) in &mut self.places {
            for (file, side) in files.iter_mut().zip(engine.output(*output, frames)) {
                append(file, side)?;
            }
        }
        Ok(())
    }

    pub fn finish(self) -> hound::Result<()> {
        let places = self.places.into_iter().flat_map(|(_, files)| files);
        let channels = self.channels.into_iter().map(|(_, file)| file);
        channels.chain(places).try_for_each(WavWriter::finalize)
    }
}

fn append(file: &mut Writer, sound: &[f64]) -> hound::Result<()> {
    sound
        .iter()
        .try_for_each(|sample| file.write_sample(*sample as f32))
}
