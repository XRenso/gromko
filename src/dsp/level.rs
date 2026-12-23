use super::{DspParams, FRAME, Frame, Processor};
use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelParams {
    pub enabled: bool,
}

impl Default for LevelParams {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// The average speech loudness that every microphone is brought to.
const TARGET_DB: f32 = -23.0;
const MIN_GAIN_DB: f32 = -12.0;
const MAX_GAIN_DB: f32 = 40.0;
/// Before any voice: a bit loud is better than a quiet voice that the denoiser takes for noise.
const START_GAIN_DB: f32 = 15.0;
/// How many frames of speech to remember: about two seconds.
const MEMORY: f32 = 200.0;

/// Auto volume. Stands before the denoiser, which suppresses a quiet voice almost completely.
///
/// Measures the loudness only where RNNoise hears speech, so the keyboard does not confuse it.
pub struct Level {
    params: LevelParams,
    voice: Box<DenoiseState<'static>>,
    level_db: f32,
    heard: f32,
    /// Noise level: falls at once to the quietest frame and slowly creeps up.
    floor_db: f32,
    gain: f32,
}

impl Level {
    pub fn new() -> Self {
        Self {
            params: LevelParams::default(),
            voice: DenoiseState::new(),
            level_db: TARGET_DB - START_GAIN_DB,
            heard: 0.0,
            floor_db: 0.0,
            gain: db(START_GAIN_DB),
        }
    }

    /// Counts a frame of speech. The first frames weigh more, to adapt from the first word.
    fn hear(&mut self, frame_db: f32) {
        self.heard = (self.heard + 1.0).min(MEMORY);
        // An average in decibels: a rare loud knock hardly moves it.
        self.level_db += (frame_db - self.level_db) / self.heard.max(5.0);
    }

    fn target_gain(&self) -> f32 {
        db((TARGET_DB - self.level_db).clamp(MIN_GAIN_DB, MAX_GAIN_DB))
    }
}

impl Default for Level {
    fn default() -> Self {
        Self::new()
    }
}

impl Processor for Level {
    fn set_params(&mut self, params: &DspParams) {
        self.params = params.level;
    }

    fn process(&mut self, frame: &mut Frame) {
        if !self.params.enabled {
            return;
        }
        for x in frame.iter_mut() {
            *x = if x.is_finite() {
                x.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
        let speech = self
            .voice
            .process_frame(&mut [0.0; FRAME], &frame.map(|x| x * 32767.0));
        let rms = (frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
        let frame_db = 20.0 * rms.max(1e-4).log10();
        self.floor_db = frame_db.min(self.floor_db + 0.02);
        // RNNoise sometimes takes steady hiss for speech, so speech must be louder than the noise.
        if speech > 0.7 && frame_db > self.floor_db + 10.0 {
            self.hear(frame_db);
        }
        // Smooth inside the frame, or the joins click.
        let step = (self.target_gain() - self.gain) * 0.2 / FRAME as f32;
        for x in frame {
            self.gain += step;
            *x = soft_limit(*x * self.gain);
        }
    }
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// Leaves values up to 0.7 alone and presses larger ones smoothly towards one.
pub(super) fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.7;
    let over = x.abs() - KNEE;
    if over <= 0.0 {
        x
    } else {
        x.signum() * (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;

    #[test]
    fn brings_any_voice_to_the_same_loudness() {
        for voice_db in [-60.0, -45.0, -30.0, -15.0] {
            let mut level = Level::new();
            (0..100).for_each(|_| level.hear(voice_db));
            let result = voice_db + 20.0 * level.target_gain().log10();
            assert!(
                (result - TARGET_DB).abs() < 1.0,
                "{voice_db} → {result:.1} dB"
            );
        }
    }

    #[test]
    fn noise_and_silence_do_not_change_gain() {
        let mut level = Level::new();
        for mut f in noise(0.01, 300).into_iter().chain([[0.0; FRAME]; 300]) {
            level.process(&mut f);
        }
        assert!((level.gain - db(START_GAIN_DB)).abs() < 0.5);
    }

    #[test]
    fn limiter_is_transparent_below_knee() {
        assert_eq!(soft_limit(-0.5), -0.5);
        assert!(soft_limit(50.0) <= 1.0 && soft_limit(0.8) > 0.75);
    }
}
