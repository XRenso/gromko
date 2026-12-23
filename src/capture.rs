//! Кусок звука для автонастройки: аудиопоток складывает пары отсчётов в очередь. На диск не пишем.

use crate::dsp::{FRAME, SAMPLE_RATE};
use rtrb::{Consumer, Producer, RingBuffer};

/// Отсчёт прямо с микрофона и он же после шумодава, до эффектов.
pub type Pair = [f32; 2];

/// Сколько кадров речи нужно: 2,5 секунды. Больше почти не уточняет результат (D-14).
const NEEDED: usize = 250;
/// Дольше не ждём.
const LIMIT: usize = 10 * SAMPLE_RATE as usize;
/// Мощность речи после шумодава. Паузы он превращает в тишину.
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

    /// Забирает накопившийся звук. `true`: речи хватает, время вышло или движок остановили.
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

    /// Растёт, только пока человек говорит.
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
        assert!(!feed(&mut capture, 0.0, 2), "молчание");
        assert_eq!(capture.progress(), 0.0);
        assert!(!feed(&mut capture, 0.1, 2));
        assert!(feed(&mut capture, 0.1, 1), "речи уже хватает");
        assert_eq!(capture.take().len(), 5 * 48_000);
    }

    #[test]
    fn stops_waiting_in_silence_and_without_sound() {
        let (mut tx, mut capture) = Capture::new();
        while tx.push([0.0; 2]).is_ok() {}
        assert!(capture.poll(), "время вышло");
        let (tx, mut capture) = Capture::new();
        drop(tx);
        assert!(capture.poll(), "движок остановили");
    }
}
