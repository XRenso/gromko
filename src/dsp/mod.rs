//! The processing chain. Inside it is always mono, 48 kHz, 10 ms frames, range [-1, 1].
//!
//! A new effect: a struct with `Processor`, its parameters in `DspParams`, a line in `Chain::new`.

mod biquad;
mod denoise;
mod gate;
mod headset;
mod level;
mod pitch;
mod resampler;
mod space;
mod voice;

pub use biquad::BandPass;
pub use denoise::{Denoise, DenoiseModel, DenoiseParams};
pub use headset::{Headset, HeadsetParams};
pub use level::{Level, LevelParams};
use pitch::Pitch;
pub use resampler::Resampler;
use space::Space;
pub use voice::VoiceParams;
use voice::{Robot, Tone, Volume};

use serde::{Deserialize, Serialize};

pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME: usize = 480;

pub type Frame = [f32; FRAME];

/// The character of the voice: what a profile stores.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    pub voice: VoiceParams,
    pub headset: HeadsetParams,
}

impl Default for Effects {
    /// The voice is untouched.
    fn default() -> Self {
        Self {
            voice: VoiceParams::default(),
            headset: HeadsetParams {
                enabled: false,
                ..Default::default()
            },
        }
    }
}

/// All sound parameters. `Copy`, to pass them to the audio thread without allocating memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DspParams {
    pub level: LevelParams,
    pub denoise: DenoiseParams,
    /// The main switch for the effects.
    pub effects_on: bool,
    pub effects: Effects,
}

impl DspParams {
    /// The effects with the main switch applied.
    pub fn active(&self) -> Effects {
        if self.effects_on {
            self.effects
        } else {
            Effects::default()
        }
    }
}

/// One processing block. The audio thread calls these methods: no allocation and no locks.
pub trait Processor: Send {
    fn set_params(&mut self, params: &DspParams);
    /// How many samples of delay the block adds.
    fn delay(&self) -> usize {
        0
    }
    fn process(&mut self, frame: &mut Frame);
}

pub struct Chain {
    /// These clean the voice up: the same for all profiles.
    cleanup: Vec<Box<dyn Processor>>,
    effects: Vec<Box<dyn Processor>>,
    clean: Frame,
}

impl Chain {
    pub fn new(params: &DspParams) -> anyhow::Result<Self> {
        let mut chain = Self::effects_only(params);
        chain.cleanup = vec![
            Box::new(Level::new()),
            Box::new(Denoise::new(params.denoise.model)?),
        ];
        chain.set_params(params);
        Ok(chain)
    }

    /// For a voice that is already clean.
    pub fn effects_only(params: &DspParams) -> Self {
        let mut chain = Self {
            cleanup: vec![],
            clean: [0.0; FRAME],
            effects: vec![
                Box::new(Tone::new()),
                Box::new(Pitch::new()),
                Box::new(Robot::new()),
                Box::new(Headset::new()),
                Box::new(Space::new()),
                Box::new(Volume::new()),
            ],
        };
        chain.set_params(params);
        chain
    }

    /// The last frame after the denoiser but before the effects.
    pub fn clean(&self) -> &Frame {
        &self.clean
    }

    pub fn delay(&self) -> usize {
        self.cleanup
            .iter()
            .chain(&self.effects)
            .map(|s| s.delay())
            .sum()
    }

    pub fn set_params(&mut self, params: &DspParams) {
        for stage in self.cleanup.iter_mut().chain(&mut self.effects) {
            stage.set_params(params);
        }
    }

    pub fn process(&mut self, frame: &mut Frame) {
        for stage in &mut self.cleanup {
            stage.process(frame);
        }
        self.clean = *frame;
        for stage in &mut self.effects {
            stage.process(frame);
        }
        for x in frame {
            *x = if x.is_finite() {
                x.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::*;

    pub fn sine(freq: f32, amp: f32, frames: usize) -> Vec<Frame> {
        let step = std::f32::consts::TAU * freq / SAMPLE_RATE as f32;
        (0..frames)
            .map(|f| std::array::from_fn(|i| amp * (step * (f * FRAME + i) as f32).sin()))
            .collect()
    }

    pub fn noise(amp: f32, frames: usize) -> Vec<Frame> {
        let mut s = 0x1234_5678_u32;
        (0..frames)
            .map(|_| {
                std::array::from_fn(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    amp * (s as f32 / u32::MAX as f32 * 2.0 - 1.0)
                })
            })
            .collect()
    }

    /// Only these voice settings, without the denoiser and auto volume.
    pub fn only(voice: VoiceParams) -> DspParams {
        let mut p = DspParams {
            effects_on: true,
            ..Default::default()
        };
        p.effects.voice = voice;
        p.level.enabled = false;
        p.denoise.enabled = false;
        p
    }

    pub fn rms(frames: &[Frame]) -> f32 {
        let n = (frames.len() * FRAME) as f32;
        (frames.iter().flatten().map(|x| x * x).sum::<f32>() / n).sqrt()
    }

    /// Runs the frames and drops the first half while the filters settle.
    pub fn run(params: &DspParams, mut frames: Vec<Frame>) -> Vec<Frame> {
        let mut chain = Chain::new(params).unwrap();
        for f in &mut frames {
            chain.process(f);
        }
        frames.split_off(frames.len() / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::{test_util::*, *};

    #[test]
    fn everything_off_is_passthrough() {
        let mut p = DspParams::default();
        p.level.enabled = false;
        p.denoise.enabled = false;
        p.effects.headset.enabled = true;
        p.effects.voice.pitch = 5.0;
        let input = sine(440.0, 0.5, 10);
        assert_eq!(run(&p, input.clone()), input[5..]);
    }

    /// Zero knobs do not change a single sample.
    #[test]
    fn empty_profile_is_passthrough() {
        let input = sine(440.0, 0.5, 10);
        assert_eq!(
            run(&only(VoiceParams::default()), input.clone()),
            input[5..]
        );
    }

    #[test]
    fn output_is_always_finite_and_in_range() {
        let mut p = only(VoiceParams::default());
        p.effects.voice = VoiceParams {
            bass_db: 12.0,
            clarity_db: 12.0,
            density: 1.0,
            soften: 1.0,
            pitch: 12.0,
            robot: 1.0,
            echo: 1.0,
            room: 1.0,
            volume_db: 12.0,
        };
        p.effects.headset = HeadsetParams {
            enabled: true,
            badness: 1.0,
            drive_db: 40.0,
            level_db: 12.0,
            ..Default::default()
        };
        let mut input = noise(5.0, 40);
        input[3][7] = f32::NAN;
        input[4][7] = f32::INFINITY;
        let mut chain = Chain::new(&p).unwrap();
        for f in &mut input {
            chain.process(f);
            assert!(f.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
        }
        // One broken sample must not mute the microphone forever.
        assert!(rms(&input[30..]) > 0.01);
    }
}
