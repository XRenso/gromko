//! Calibration: compares the voice with average human speech and sets the quality knobs.

use crate::{
    capture::Pair,
    dsp::{BandPass, Chain, DspParams, Effects, FRAME, Frame, VoiceParams},
    lang::tr,
};
use anyhow::{Result, bail};

/// How much quieter a band is than the middle (300-1000 Hz) in average speech, dB. From the table of
/// the long-term speech spectrum (Byrne et al., 1994): it is almost the same in all languages.
const BASS_DB: f32 = -2.3;
const CLARITY_DB: f32 = -15.2;
const HISS_DB: f32 = -19.1;
/// In a voice chat clear words matter more than accuracy.
const EXTRA_CLARITY_DB: f32 = 2.0;
/// We correct only a part of the difference: a voice has its own character.
const PART: f32 = 0.7;
/// Speech loudness at the output.
const LOUDNESS_DB: f32 = -20.0;

pub struct Tuned {
    pub voice: VoiceParams,
    /// The result in simple words.
    pub notes: Vec<String>,
}

fn db(power: f32) -> f32 {
    10.0 * power.max(1e-10).log10()
}

fn frame_levels(samples: &[f32]) -> Vec<f32> {
    let (frames, _) = samples.as_chunks::<FRAME>();
    let power = |f: &Frame| f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
    frames.iter().map(|f| db(power(f))).collect()
}

/// The level that a `part` of the frames is quieter than.
fn percentile(levels: &[f32], part: f32) -> f32 {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let i = (part * sorted.len() as f32) as usize;
    sorted
        .get(i.min(sorted.len().max(1) - 1))
        .copied()
        .unwrap_or(-100.0)
}

/// A person reads a phrase. Pauses in the recording do no harm.
pub fn tune(speech: &[Pair]) -> Result<Tuned> {
    let raw: Vec<f32> = speech.iter().map(|p| p[0]).collect();
    let clean: Vec<f32> = speech.iter().map(|p| p[1]).collect();
    let levels = frame_levels(&clean);
    let loud = percentile(&levels, 0.95);
    let is_speech = |level: f32| level > (loud - 25.0).max(-55.0);
    let spoken: Vec<f32> = levels.iter().copied().filter(|l| is_speech(*l)).collect();
    if loud < -50.0 || spoken.len() < 100 {
        bail!(tr!(
            "Your voice is almost silent. Check the microphone in the settings and say the phrase again."
        ));
    }

    let mut bands = [
        BandPass::new(100.0, 250.0),
        BandPass::new(300.0, 1000.0),
        BandPass::new(2500.0, 5500.0),
        BandPass::new(5500.0, 10_000.0),
    ];
    let mut power = [0.0f32; 4];
    for (frame, level) in clean.as_chunks::<FRAME>().0.iter().zip(&levels) {
        for x in frame {
            for (band, sum) in bands.iter_mut().zip(&mut power) {
                let y = band.process(*x);
                if is_speech(*level) {
                    *sum += y * y;
                }
            }
        }
    }
    let [bass, middle, clarity, hiss] = power.map(db);
    let half = |v: f32| (v * 2.0).round() / 2.0;
    let bass_db = half((BASS_DB - (bass - middle)).clamp(-9.0, 6.0) * PART);
    let missing = CLARITY_DB + EXTRA_CLARITY_DB - (clarity - middle);
    let clarity_db = half(missing.clamp(-6.0, 7.0) * PART);
    // More clarity also lifts the hissing sounds.
    let extra_hiss = (hiss - middle) + clarity_db * 0.5 - HISS_DB;
    let step = |v: f32| (v * 20.0).round() / 20.0;
    let spread = loud - percentile(&spoken, 0.3);
    let mut voice = VoiceParams {
        bass_db,
        clarity_db,
        soften: step((extra_hiss / 12.0).clamp(0.0, 0.8)),
        density: step(((spread - 8.0) / 16.0).clamp(0.15, 0.7)),
        ..Default::default()
    };
    voice.volume_db = half((LOUDNESS_DB - loudness(&clean, voice)?).clamp(-6.0, 9.0));

    let mut notes = vec![];
    let mut note = |on: bool, text: &str| {
        if on {
            notes.push(text.to_owned());
        }
    };
    note(bass_db >= 1.0, tr!("Your voice lacked bass, added some"));
    note(bass_db <= -1.0, tr!("Removed extra bass and boom"));
    note(clarity_db >= 1.0, tr!("Made the words clearer"));
    note(clarity_db <= -1.0, tr!("Softened the harshness"));
    note(voice.soften >= 0.15, tr!("Softened \"s\" and \"sh\""));
    note(true, tr!("Evened out quiet and loud words"));
    let clipped = raw.iter().filter(|x| x.abs() > 0.985).count();
    note(
        clipped * 2000 > raw.len(),
        tr!("The microphone is overloaded: move back or lower its volume in Windows"),
    );
    // Noise is heard where there is silence after the denoiser. Without pauses we cannot judge.
    let raw_levels = frame_levels(&raw);
    let pauses = raw_levels.iter().zip(&levels);
    let noise: Vec<f32> = pauses
        .filter(|(_, l)| **l < -70.0)
        .map(|(r, _)| *r)
        .collect();
    let gap = percentile(&raw_levels, 0.9) - percentile(&noise, 0.5);
    note(
        noise.len() >= 20 && gap < 20.0,
        tr!("It is noisy around: put the microphone closer to your mouth"),
    );
    Ok(Tuned { voice, notes })
}

/// Speech loudness after the effects, by the loudest quarter of frames.
fn loudness(clean: &[f32], voice: VoiceParams) -> Result<f32> {
    let mut chain = Chain::effects_only(&DspParams {
        effects_on: true,
        effects: Effects {
            voice,
            ..Default::default()
        },
        ..Default::default()
    });
    let mut out: Vec<f32> = Vec::with_capacity(clean.len());
    for frame in clean.as_chunks::<FRAME>().0 {
        let mut frame = *frame;
        chain.process(&mut frame);
        out.extend(frame);
    }
    Ok(percentile(&frame_levels(&out), 0.875))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise that looks like speech: 200 ms syllables, `tilt` from 0 (bright) to 1 (dull).
    fn speech(seconds: usize, tilt: f32, gain: f32) -> Vec<Pair> {
        let (mut low, mut lower, mut seed) = (0.0f32, 0.0f32, 7u32);
        (0..seconds * 48_000)
            .map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let white = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                // Like a voice: the higher, the quieter, and quite steeply.
                low += (white - low) * 0.05;
                lower += (low - lower) * 0.1;
                let syllable = if (i / 9600) % 3 == 2 { 0.0 } else { 1.0 };
                let x = (lower * 4.0 + white * 0.5 * (1.0 - tilt)) * syllable * gain;
                [x, x]
            })
            .collect()
    }

    #[test]
    fn dull_voice_gets_more_clarity_than_bright() {
        let tuned = |tilt| tune(&speech(3, tilt, 0.3)).unwrap().voice;
        let (dull, bright) = (tuned(0.95), tuned(0.0));
        assert!(
            dull.clarity_db > bright.clarity_db + 2.0,
            "{dull:?} {bright:?}"
        );
        assert!(bright.soften > dull.soften, "{dull:?} {bright:?}");
        for v in [dull, bright] {
            assert_eq!((v.pitch, v.robot, v.echo, v.room), (0.0, 0.0, 0.0, 0.0));
        }
    }

    #[test]
    fn loudness_ends_up_the_same() {
        for gain in [0.15, 0.5] {
            let voice = tune(&speech(3, 0.5, gain)).unwrap().voice;
            let clean: Vec<f32> = speech(3, 0.5, gain).iter().map(|p| p[1]).collect();
            let level = loudness(&clean, voice).unwrap();
            assert!((level - LOUDNESS_DB).abs() < 2.0, "{gain}: {level:.1} dB");
        }
    }

    #[test]
    fn silence_and_short_speech_are_refused() {
        assert!(tune(&vec![[0.0; 2]; 48_000 * 3]).is_err());
        assert!(tune(&speech(1, 0.5, 0.3)).is_err());
        assert!(tune(&[]).is_err());
    }
}
