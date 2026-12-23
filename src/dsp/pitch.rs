use super::{DspParams, Frame, Processor};

/// Память звука, степень двойки: позиция берётся маской.
const SIZE: usize = 8192;
/// Длина прыжка: один или несколько периодов голоса. Короче склейки нельзя, иначе на октаву
/// вверх голова догонит настоящее раньше, чем склейка закончится.
const SHORTEST: usize = 256;
const LONGEST: usize = 960;
/// Склейка двух кусков.
const FADE: usize = 240;
/// Ближе этого к настоящему не читаем: во время склейки голова ещё движется вперёд.
const NEAR: f32 = FADE as f32 + 16.0;
const FAR: f32 = LONGEST as f32 + 64.0;

/// Меняет высоту голоса, не меняя скорость речи.
///
/// Читаем звук быстрее или медленнее, чем пишем. Когда голова чтения уходит слишком далеко,
/// она прыгает на целое число периодов голоса, поэтому стыка почти не слышно.
pub struct Pitch {
    ratio: f32,
    memory: Box<[f32]>,
    write: usize,
    /// На сколько отсчётов чтение отстаёт от записи.
    lag: f32,
    old_lag: f32,
    fade: usize,
}

impl Pitch {
    pub fn new() -> Self {
        Self {
            ratio: 1.0,
            memory: vec![0.0; SIZE].into(),
            write: 0,
            lag: NEAR,
            old_lag: NEAR,
            fade: 0,
        }
    }

    fn at(&self, back: usize) -> f32 {
        self.memory[self.write.wrapping_sub(back) % SIZE]
    }

    fn read(&self, lag: f32) -> f32 {
        // Ближе настоящего ничего нет. Упрёмся, только если высоту крутят прямо во время склейки.
        let lag = lag.max(1.0);
        let whole = lag as usize;
        let t = 1.0 - lag.fract();
        // От прошлого к настоящему, читаем между `b` и `c`.
        let [a, b, c, d] = [whole + 2, whole + 1, whole, whole - 1].map(|n| self.at(n));
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    }

    /// Прыжок, после которого звук больше всего похож на то, что звучало бы без него.
    fn best_jump(&self, back: bool) -> f32 {
        let here = self.lag as usize;
        let mut best = (f32::MIN, LONGEST);
        for jump in (SHORTEST..=LONGEST).step_by(2) {
            let there = if back { here + jump } else { here - jump };
            let (mut same, mut energy) = (0.0, 1e-6);
            for i in (0..LONGEST).step_by(6) {
                let (x, y) = (self.at(here + i), self.at(there + i));
                same += x * y;
                energy += y * y;
            }
            let score = same / f32::sqrt(energy);
            if score > best.0 {
                best = (score, jump);
            }
        }
        best.1 as f32
    }

    fn sample(&mut self, x: f32) -> f32 {
        self.write = (self.write + 1) % SIZE;
        self.memory[self.write] = x;
        let drift = 1.0 - self.ratio;
        self.lag += drift;
        if self.fade == 0 {
            let jump = if drift < 0.0 && self.lag < NEAR {
                self.best_jump(true)
            } else if drift > 0.0 && self.lag > FAR {
                -self.best_jump(false)
            } else {
                return self.read(self.lag);
            };
            self.old_lag = self.lag;
            self.lag += jump;
            self.fade = FADE;
        } else {
            self.old_lag += drift;
        }
        let k = self.fade as f32 / FADE as f32;
        self.fade -= 1;
        self.read(self.lag) * (1.0 - k) + self.read(self.old_lag) * k
    }
}

impl Processor for Pitch {
    fn set_params(&mut self, params: &DspParams) {
        let ratio = 2f32.powf(params.active().voice.pitch.clamp(-12.0, 12.0) / 12.0);
        if self.ratio == 1.0 && ratio != 1.0 {
            self.memory.fill(0.0);
        }
        self.ratio = ratio;
    }

    /// Отставание гуляет, это его середина.
    fn delay(&self) -> usize {
        if self.ratio == 1.0 { 0 } else { 600 }
    }

    fn process(&mut self, frame: &mut Frame) {
        if self.ratio != 1.0 {
            for x in frame {
                *x = self.sample(*x);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Chain, VoiceParams, test_util::*};

    /// Ползунок крутят на ходу через ноль и обратно.
    #[test]
    fn survives_live_changes() {
        let mut chain = Chain::new(&only(VoiceParams::default())).unwrap();
        for (i, mut f) in sine(150.0, 0.3, 600).into_iter().enumerate() {
            let pitch = ((i * 7) % 49) as f32 / 2.0 - 12.0;
            chain.set_params(&only(VoiceParams {
                pitch,
                ..Default::default()
            }));
            chain.process(&mut f);
            assert!(f.iter().all(|x| x.abs() < 0.5));
        }
    }

    #[test]
    fn shifts_pitch_and_keeps_level() {
        for pitch in [-12.0, -5.0, 0.5, 7.0, 12.0f32] {
            let params = only(VoiceParams {
                pitch,
                ..Default::default()
            });
            let out = run(&params, sine(200.0, 0.3, 400));
            let level = rms(&out) / (0.3 / 2f32.sqrt());
            assert!((level - 1.0).abs() < 0.05, "{pitch}: громкость {level:.2}");
            let flat: Vec<f32> = out.into_iter().flatten().collect();
            let crossings = flat
                .windows(2)
                .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
                .count() as f32;
            let expected = 200.0 * 2f32.powf(pitch / 12.0) * 2.0;
            assert!(
                (crossings / expected - 1.0).abs() < 0.03,
                "{pitch}: {crossings} вместо {expected}"
            );
            // Плохая склейка щёлкает: соседние отсчёты резко расходятся.
            let steepest = flat
                .windows(2)
                .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
            assert!(steepest < 0.04, "{pitch}: скачок {steepest:.3}");
        }
    }
}
