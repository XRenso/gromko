//! Тон голоса, робот и громкость. Всё по нулям значит «голос не тронут».

use super::{DspParams, Frame, Processor, SAMPLE_RATE, biquad::Biquad, level::soft_limit};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Простые ручки профиля. Доли 0..1, ноль везде выключает эффект.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceParams {
    pub bass_db: f32,
    pub clarity_db: f32,
    /// Сжатие: тихие слова громче, громкие тише.
    pub density: f32,
    /// Смягчение «с» и «ш».
    pub soften: f32,
    /// Высота голоса в полутонах.
    pub pitch: f32,
    pub robot: f32,
    pub echo: f32,
    pub room: f32,
    pub volume_db: f32,
}

pub(super) fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// Коэффициент сглаживания для времени в секундах.
fn smoothing(seconds: f32) -> f32 {
    1.0 - (-1.0 / (seconds * SAMPLE_RATE as f32)).exp()
}

/// Огибающая: быстро растёт, медленно опадает.
#[derive(Default)]
struct Envelope(f32);

impl Envelope {
    fn follow(&mut self, x: f32, attack: f32, release: f32) -> f32 {
        let k = if x > self.0 { attack } else { release };
        self.0 += (x - self.0) * k;
        self.0
    }
}

/// Бас, чёткость, шипящие и плотность.
pub struct Tone {
    p: VoiceParams,
    bass: Biquad,
    clarity: Biquad,
    /// Низ голоса, всё остальное считаем шипящими. В сумме они дают ровно исходный звук.
    low: f32,
    split: f32,
    low_env: Envelope,
    high_env: Envelope,
    loud: Envelope,
    fast: f32,
    slow: f32,
}

impl Tone {
    pub fn new() -> Self {
        Self {
            p: VoiceParams::default(),
            bass: Biquad::identity(),
            clarity: Biquad::identity(),
            low: 0.0,
            split: smoothing(1.0 / (TAU * 3500.0)),
            low_env: Envelope::default(),
            high_env: Envelope::default(),
            loud: Envelope::default(),
            fast: smoothing(0.003),
            slow: smoothing(0.1),
        }
    }

    fn soften(&mut self, x: f32) -> f32 {
        self.low += (x - self.low) * self.split;
        let high = x - self.low;
        let low_level = self.low_env.follow(self.low.abs(), self.fast, self.fast);
        let high_level = self.high_env.follow(high.abs(), self.fast, self.fast);
        // В гласных верха намного меньше низа, в «с» и «ш» наоборот.
        let excess = high_level / (low_level * 0.6 + 1e-5);
        let gain = excess.max(1.0).powf(-1.5).max(0.1);
        self.low + high * (1.0 + (gain - 1.0) * self.p.soften)
    }

    fn compress(&mut self, x: f32) -> f32 {
        const THRESHOLD_DB: f32 = -32.0;
        /// Речь с такой огибающей после сжатия остаётся той же громкости.
        const KEEP_DB: f32 = -22.0;
        let level = self.loud.follow(x.abs(), self.fast, self.slow);
        let level_db = 20.0 * level.max(1e-5).log10();
        // Во сколько раз сжимаем: до 5.
        let slope = 1.0 - 1.0 / (1.0 + 4.0 * self.p.density);
        let gain_db = (KEEP_DB - THRESHOLD_DB) * slope - (level_db - THRESHOLD_DB).max(0.0) * slope;
        x * db(gain_db)
    }
}

impl Processor for Tone {
    fn set_params(&mut self, params: &DspParams) {
        self.p = params.active().voice;
        self.bass.set_low_shelf(200.0, self.p.bass_db);
        self.clarity.set_peak(3800.0, 0.6, self.p.clarity_db);
    }

    fn process(&mut self, frame: &mut Frame) {
        for x in frame {
            if self.p.bass_db != 0.0 {
                *x = self.bass.process(*x);
            }
            if self.p.clarity_db != 0.0 {
                *x = self.clarity.process(*x);
            }
            if self.p.soften > 0.0 {
                *x = self.soften(*x);
            }
            if self.p.density > 0.0 {
                *x = self.compress(*x);
            }
        }
    }
}

/// Металлический голос: короткое эхо звенит на одной ноте, модуляция добавляет дребезг.
pub struct Robot {
    mix: f32,
    phase: f32,
    ring: Box<[f32]>,
    at: usize,
}

impl Robot {
    pub fn new() -> Self {
        Self {
            mix: 0.0,
            phase: 0.0,
            ring: vec![0.0; SAMPLE_RATE as usize / 110].into(),
            at: 0,
        }
    }
}

impl Processor for Robot {
    fn set_params(&mut self, params: &DspParams) {
        self.mix = params.active().voice.robot.clamp(0.0, 1.0);
    }

    fn process(&mut self, frame: &mut Frame) {
        if self.mix == 0.0 {
            return;
        }
        for x in frame {
            self.phase = (self.phase + 55.0 / SAMPLE_RATE as f32).fract();
            let buzz = *x * (0.3 + 0.9 * (self.phase * TAU).sin().abs());
            let y = buzz + self.ring[self.at] * 0.72;
            self.ring[self.at] = y;
            self.at = (self.at + 1) % self.ring.len();
            *x += (y * 0.65 - *x) * self.mix;
        }
    }
}

/// Громкость в самом конце, с мягким ограничением вместо хрипа.
pub struct Volume {
    on: bool,
    target: f32,
    gain: f32,
}

impl Volume {
    pub fn new() -> Self {
        Self {
            on: false,
            target: 1.0,
            gain: 1.0,
        }
    }
}

impl Processor for Volume {
    fn set_params(&mut self, params: &DspParams) {
        self.on = params.effects_on;
        self.target = db(params.active().voice.volume_db);
    }

    fn process(&mut self, frame: &mut Frame) {
        if !self.on {
            self.gain = 1.0;
            return;
        }
        for x in frame {
            self.gain += (self.target - self.gain) * 0.001;
            *x = soft_limit(*x * self.gain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;

    fn gain_db(voice: VoiceParams, freq: f32, amp: f32) -> f32 {
        let input = sine(freq, amp, 100);
        let before = rms(&input[50..]);
        20.0 * (rms(&run(&only(voice), input)) / before).log10()
    }

    #[test]
    fn bass_and_clarity_move_their_own_bands() {
        let bass = VoiceParams {
            bass_db: 6.0,
            ..Default::default()
        };
        assert!((gain_db(bass, 80.0, 0.1) - 6.0).abs() < 1.0);
        assert!(gain_db(bass, 3000.0, 0.1).abs() < 0.3);
        let clarity = VoiceParams {
            clarity_db: 6.0,
            ..Default::default()
        };
        assert!((gain_db(clarity, 3800.0, 0.1) - 6.0).abs() < 0.5);
        assert!(gain_db(clarity, 150.0, 0.1).abs() < 0.5);
    }

    #[test]
    fn density_lifts_quiet_and_holds_loud() {
        let dense = VoiceParams {
            density: 1.0,
            ..Default::default()
        };
        let (quiet, loud) = (gain_db(dense, 500.0, 0.03), gain_db(dense, 500.0, 0.6));
        assert!(quiet > 3.0 && loud < -6.0, "{quiet:.1} {loud:.1}");
    }

    #[test]
    fn soften_touches_only_hissing() {
        let soft = VoiceParams {
            soften: 1.0,
            ..Default::default()
        };
        let hiss = gain_db(soft, 8000.0, 0.2);
        assert!(hiss < -4.0, "{hiss:.1} дБ");
        assert!(gain_db(soft, 400.0, 0.2).abs() < 0.3);
    }
}
