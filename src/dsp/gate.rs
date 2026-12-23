use super::{FRAME, Frame};
use nnnoiseless::DenoiseState;

/// How sure RNNoise is that this is speech, before and after the denoiser. Both agree: it is speech.
const BEFORE: f32 = 0.4;
const AFTER: f32 = 0.35;
/// Quieter than this after the denoiser, dB, is only what is left of the noise.
const SILENCE_DB: f32 = -55.0;
/// Louder than this after the denoiser, dB, is most likely speech. Snaps and breath come out quieter.
const LIKELY_DB: f32 = -42.0;
/// RNNoise hardly sees a first "s", "sh" or "h" as speech, but it is not the zero of a knock either.
const CONSONANT: f32 = 0.02;
const CONSONANT_DB: f32 = -38.0;
/// How many frames to stay open after speech, so that pauses inside a phrase are not cut...
const HOLD: u32 = 20;
/// ...and after a sound that never proved to be speech.
const SHORT_HOLD: u32 = 8;
/// In how many frames it then fades out.
const FADE: f32 = 12.0;

/// The gate: full silence between phrases. The denoiser leaves tails of clicks and breath in pauses.
///
/// We hear the sound before the denoiser earlier than it comes out of the network, so there is time
/// to open for the start of a word. Loud keys fool one detector, but almost never both at once.
pub struct Gate {
    before: Box<DenoiseState<'static>>,
    after: Box<DenoiseState<'static>>,
    /// Frames since speech, or something like a consonant, was heard before the denoiser.
    since_speech: u32,
    since_consonant: u32,
    /// How many more frames to stay open.
    hold: u32,
    gain: f32,
}

impl Gate {
    pub fn new() -> Self {
        Self {
            before: DenoiseState::new(),
            after: DenoiseState::new(),
            since_speech: u32::MAX,
            since_consonant: u32::MAX,
            hold: 0,
            gain: 0.0,
        }
    }

    /// `lead`: how many frames `input` is ahead of `clean`.
    pub fn process(&mut self, input: &Frame, clean: &mut Frame, lead: usize) {
        let before = speech(&mut self.before, input);
        let after = speech(&mut self.after, clean);
        let power = clean.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
        let level_db = 10.0 * power.max(1e-10).log10();
        let recent = |since: &mut u32, heard: bool| {
            *since = if heard { 0 } else { since.saturating_add(1) };
            *since <= lead as u32
        };
        let speech = recent(&mut self.since_speech, before > BEFORE);
        let consonant = recent(&mut self.since_consonant, before > CONSONANT);

        let target = if speech && after > AFTER && level_db > SILENCE_DB {
            self.hold = HOLD;
            1.0
        } else if speech && level_db > LIKELY_DB || consonant && level_db > CONSONANT_DB {
            self.hold = self.hold.max(SHORT_HOLD);
            1.0
        } else if self.hold > 0 {
            self.hold -= 1;
            self.gain
        } else {
            (self.gain - 1.0 / FADE).max(0.0)
        };
        // Smooth inside the frame, or the joins click.
        let step = (target - self.gain) / FRAME as f32;
        for x in clean {
            self.gain += step;
            *x *= self.gain;
        }
        self.gain = target;
    }
}

fn speech(net: &mut DenoiseState<'static>, frame: &Frame) -> f32 {
    net.process_frame(&mut [0.0; FRAME], &frame.map(|x| x * 32767.0))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;
    use std::f32::consts::TAU;

    /// A vowel: harmonics of the pitch, shaped by formants, with syllables and live intonation.
    fn voice(frames: usize) -> Vec<Frame> {
        let mut phase = 0.0;
        (0..frames)
            .map(|n| {
                std::array::from_fn(|i| {
                    let t = (n * FRAME + i) as f32 / 48_000.0;
                    let pitch = 125.0 + 20.0 * (TAU * 0.9 * t).sin();
                    phase += pitch / 48_000.0;
                    let formant = |f: f32, at: f32, width: f32| (-((f - at) / width).powi(2)).exp();
                    let sum: f32 = (1..30)
                        .map(|h| {
                            let f = h as f32 * pitch;
                            let a = formant(f, 600.0, 250.0)
                                + 0.5 * formant(f, 1300.0, 300.0)
                                + 0.2 * formant(f, 2500.0, 400.0);
                            a * (TAU * phase * h as f32).sin()
                        })
                        .sum();
                    let syllable = 0.55 + 0.45 * (TAU * 3.5 * t).sin();
                    sum * syllable * 0.08
                })
            })
            .collect()
    }

    fn pass(gate: &mut Gate, sound: &[Frame]) -> f32 {
        let out: Vec<Frame> = sound
            .iter()
            .map(|f| {
                let mut out = *f;
                gate.process(f, &mut out, 0);
                out
            })
            .collect();
        rms(&out) / rms(sound)
    }

    #[test]
    fn voice_passes_and_the_rest_is_silent() {
        let mut gate = Gate::new();
        // Dull fan noise: RNNoise is unstable on flat white noise.
        let mut quiet = noise(0.005, 200);
        let mut low = 0.0;
        for x in quiet.iter_mut().flatten() {
            low += (*x - low) * 0.1;
            *x = low;
        }
        assert!(pass(&mut gate, &quiet) < 0.01, "noise before speech");
        let voice = voice(200);
        assert!(pass(&mut gate, &voice[..50]) > 0.5, "start of speech");
        assert!(pass(&mut gate, &voice[50..]) > 0.99, "speech");
        pass(&mut gate, &quiet[..60]);
        assert!(pass(&mut gate, &quiet[60..]) < 0.01, "noise after speech");
    }
}
