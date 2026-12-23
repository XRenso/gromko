//! A piece of sound for calibration: the audio thread puts sample pairs into a queue. Nothing goes to disk.

use crate::dsp::{FRAME, SAMPLE_RATE};
use rtrb::{Consumer, Producer, RingBuffer};

/// A sample straight from the microphone, and the same one after the denoiser but before the effects.
pub type Pair = [f32; 2];

/// How many frames of speech we need: 2.5 seconds. More adds almost nothing (D-14).
const NEEDED: usize = 250;
/// Do not wait longer than this.
const LIMIT: usize = 10 * SAMPLE_RATE as usize;
/// Speech power after the denoiser, which turns pauses into silence.
const SPEECH: f32 = 1e-5;

pub struct Capture {
    samples: Consumer<Pair>,
    heard: Vec<Pair>,
    checked: usize,
    spoken: usize,
}

impl Capture {
    pub fn new() -> (Producer<Pair>, Self) {
        let (tx, samples) = RingBuffer::new(LIMIT);
        let capture = Self {
            samples,
            heard: vec![],
            checked: 0,
            spoken: 0,
        };
        (tx, capture)
    }

    /// Takes the collected sound. `true`: enough speech, time is up, or the engine stopped.
    pub fn poll(&mut self) -> bool {
        let stopped = self.samples.is_abandoned();
        self.heard
            .extend(std::iter::from_fn(|| self.samples.pop().ok()));
        let (frames, _) = self.heard[self.checked..].as_chunks::<FRAME>();
        for frame in frames {
            let power = frame.iter().map(|p| p[1] * p[1]).sum::<f32>() / FRAME as f32;
            self.spoken += usize::from(power > SPEECH);
        }
        self.checked += frames.len() * FRAME;
        stopped || self.spoken >= NEEDED || self.heard.len() >= LIMIT
    }

    /// Grows only while the person speaks.
    pub fn progress(&self) -> f32 {
        self.spoken as f32 / NEEDED as f32
    }

    pub fn take(self) -> Vec<Pair> {
        self.heard
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_speech_not_for_time() {
        let (mut tx, mut capture) = Capture::new();
        let mut feed = |capture: &mut Capture, clean, seconds: usize| {
            (0..seconds * 48_000).for_each(|_| tx.push([0.1, clean]).unwrap());
            capture.poll()
        };
        assert!(!feed(&mut capture, 0.0, 2), "silence");
        assert_eq!(capture.progress(), 0.0);
        assert!(!feed(&mut capture, 0.1, 2));
        assert!(feed(&mut capture, 0.1, 1), "enough speech");
        assert_eq!(capture.take().len(), 5 * 48_000);
    }

    #[test]
    fn stops_waiting_in_silence_and_without_sound() {
        let (mut tx, mut capture) = Capture::new();
        while tx.push([0.0; 2]).is_ok() {}
        assert!(capture.poll(), "time is up");
        let (tx, mut capture) = Capture::new();
        drop(tx);
        assert!(capture.poll(), "the engine stopped");
    }
}
