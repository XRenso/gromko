use super::{DspParams, Frame, Processor, SAMPLE_RATE, biquad::Biquad};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Параметры при `badness` = 1. Меньшие значения плавно ведут к чистому звуку.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeadsetParams {
    pub enabled: bool,
    /// Общий ползунок «насколько всё плохо», 0..1.
    pub badness: f32,
    /// Усиление перед срезом пиков, то есть перегруз.
    pub drive_db: f32,
    pub low_cut_hz: f32,
    pub high_cut_hz: f32,
    /// Подъём середины: «звук из коробки».
    pub nasal_db: f32,
    /// Частота дискретизации «старого скайпа».
    pub lofi_rate_hz: f32,
    pub bits: f32,
    /// Громкость шипения и гула, 0..1.
    pub hiss: f32,
    pub hum: f32,
    pub level_db: f32,
}

impl HeadsetParams {
    pub const SKYPE_2011: Self = Self {
        enabled: true,
        badness: 0.8,
        drive_db: 18.0,
        low_cut_hz: 300.0,
        high_cut_hz: 3400.0,
        nasal_db: 8.0,
        lofi_rate_hz: 11_025.0,
        bits: 10.0,
        hiss: 0.25,
        hum: 0.1,
        level_db: -8.0,
    };
    pub const CS_16: Self = Self {
        drive_db: 34.0,
        low_cut_hz: 250.0,
        high_cut_hz: 3800.0,
        nasal_db: 11.0,
        lofi_rate_hz: 8_000.0,
        bits: 7.0,
        hiss: 0.45,
        hum: 0.35,
        level_db: -9.0,
        badness: 1.0,
        ..Self::SKYPE_2011
    };
    pub const RADIO: Self = Self {
        drive_db: 26.0,
        low_cut_hz: 500.0,
        high_cut_hz: 2600.0,
        nasal_db: 9.0,
        lofi_rate_hz: 8_000.0,
        bits: 9.0,
        hiss: 0.6,
        hum: 0.0,
        level_db: -8.0,
        badness: 1.0,
        ..Self::SKYPE_2011
    };

    fn effective(&self) -> Self {
        let k = self.badness.clamp(0.0, 1.0);
        let lerp = |clean: f32, bad: f32| clean + (bad - clean) * k;
        // Частоты слышим логарифмически, поэтому и двигаем их так же.
        let glide = |clean: f32, bad: f32| clean * (bad / clean).powf(k);
        Self {
            drive_db: lerp(0.0, self.drive_db),
            low_cut_hz: glide(40.0, self.low_cut_hz),
            high_cut_hz: glide(18_000.0, self.high_cut_hz),
            nasal_db: lerp(0.0, self.nasal_db),
            lofi_rate_hz: glide(SAMPLE_RATE as f32, self.lofi_rate_hz),
            bits: lerp(16.0, self.bits),
            hiss: lerp(0.0, self.hiss),
            hum: lerp(0.0, self.hum),
            level_db: lerp(0.0, self.level_db),
            ..*self
        }
    }
}

impl Default for HeadsetParams {
    fn default() -> Self {
        Self::SKYPE_2011
    }
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// Имитация дешёвой гарнитуры.
pub struct Headset {
    p: HeadsetParams,
    drive: f32,
    level: f32,
    steps: f32,
    high_pass: [Biquad; 2],
    low_pass: [Biquad; 2],
    nasal: Biquad,
    /// Удержание отсчёта для пониженной частоты.
    hold_phase: f32,
    held: f32,
    hum_phase: f32,
    rng: u32,
}

impl Headset {
    pub fn new() -> Self {
        let mut s = Self {
            p: HeadsetParams::default(),
            drive: 1.0,
            level: 1.0,
            steps: 1.0,
            high_pass: [Biquad::identity(); 2],
            low_pass: [Biquad::identity(); 2],
            nasal: Biquad::identity(),
            hold_phase: 0.0,
            held: 0.0,
            hum_phase: 0.0,
            rng: 0x9E37_79B9,
        };
        s.set_params(&DspParams::default());
        s
    }

    fn white(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    fn sample(&mut self, x: f32) -> f32 {
        let x = if x.is_finite() { x } else { 0.0 };

        // 1. Перегруз до фильтров: бас и «п-п-п» в микрофон ломают весь звук, как в жизни.
        //    Плюс и минус срезаются по-разному, отсюда характерный хрип.
        let x = (x * self.drive).clamp(-0.8, 1.0);

        // 2. Дешёвый динамик и провод.
        self.hum_phase = (self.hum_phase + 50.0 / SAMPLE_RATE as f32).fract();
        let t = self.hum_phase * TAU;
        // Основной тон 50 Гц срезал бы фильтр, слышны именно гармоники.
        let hum = ((t * 7.0).sin() + 0.6 * (t * 9.0).sin() + 0.4 * (t * 13.0).sin()) * 0.03;
        let mut x = x + hum * self.p.hum + self.white() * 0.05 * self.p.hiss;

        // 3. Узкая полоса и «коробка».
        for f in self.high_pass.iter_mut().chain(&mut self.low_pass) {
            x = f.process(x);
        }
        x = self.nasal.process(x);

        // 4. Песок: низкая частота дискретизации и мало бит.
        self.hold_phase += self.p.lofi_rate_hz / SAMPLE_RATE as f32;
        if self.hold_phase >= 1.0 {
            self.hold_phase = self.hold_phase.fract();
            self.held = (x * self.steps).round() / self.steps;
        }
        self.held * self.level
    }
}

impl Default for Headset {
    fn default() -> Self {
        Self::new()
    }
}

impl Processor for Headset {
    fn set_params(&mut self, params: &DspParams) {
        let p = params.active().headset.effective();
        self.drive = db(p.drive_db);
        self.level = db(p.level_db);
        self.steps = 2f32.powf(p.bits - 1.0);
        self.high_pass
            .iter_mut()
            .for_each(|f| f.set_high_pass(p.low_cut_hz));
        self.low_pass
            .iter_mut()
            .for_each(|f| f.set_low_pass(p.high_cut_hz));
        self.nasal.set_peak(1500.0, 1.2, p.nasal_db);
        self.p = p;
    }

    fn process(&mut self, frame: &mut Frame) {
        if self.p.enabled {
            for x in frame {
                *x = self.sample(*x);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;

    fn only_headset(h: HeadsetParams) -> DspParams {
        let mut p = only(Default::default());
        p.effects.headset = h;
        p
    }

    fn gain_db(h: HeadsetParams, freq: f32, amp: f32) -> f32 {
        let input = sine(freq, amp, 100);
        let before = rms(&input[50..]);
        20.0 * (rms(&run(&only_headset(h), input)) / before).log10()
    }

    fn linear() -> HeadsetParams {
        HeadsetParams {
            badness: 1.0,
            drive_db: 0.0,
            hiss: 0.0,
            hum: 0.0,
            bits: 16.0,
            level_db: 0.0,
            ..HeadsetParams::SKYPE_2011
        }
    }

    #[test]
    fn passes_voice_band_and_cuts_the_rest() {
        assert!(gain_db(linear(), 1500.0, 0.1) > 3.0);
        assert!(gain_db(linear(), 60.0, 0.1) < -30.0);
        assert!(gain_db(linear(), 12_000.0, 0.1) < -30.0);
    }

    #[test]
    fn overload_compresses_loud_sound() {
        let cs = HeadsetParams {
            hiss: 0.0,
            hum: 0.0,
            ..HeadsetParams::CS_16
        };
        assert!(gain_db(cs, 1000.0, 0.01) - gain_db(cs, 1000.0, 0.5) > 12.0);
    }

    #[test]
    fn zero_badness_is_almost_clean() {
        let clean = HeadsetParams {
            badness: 0.0,
            ..HeadsetParams::CS_16
        };
        assert!(gain_db(clean, 1000.0, 0.3).abs() < 0.5);
    }

    #[test]
    fn presets_have_similar_loudness() {
        for (name, preset) in [
            ("скайп", HeadsetParams::SKYPE_2011),
            ("cs", HeadsetParams::CS_16),
            ("рация", HeadsetParams::RADIO),
        ] {
            let level = 20.0 * rms(&run(&only_headset(preset), sine(700.0, 0.2, 100))).log10();
            assert!((-20.0..-3.0).contains(&level), "{name}: {level:.1} дБ");
        }
    }
}
