use super::{FRAME, Frame};
use nnnoiseless::DenoiseState;

/// Уверенность RNNoise, что это речь, до шумодава и после него. Согласны оба: точно речь.
const BEFORE: f32 = 0.4;
const AFTER: f32 = 0.35;
/// Тише этого после шумодава, дБ, речи уже не разобрать: это остатки шума.
const SILENCE_DB: f32 = -55.0;
/// Громче этого после шумодава, дБ: скорее всего, речь. Щелчки пальцами и дыхание он давит сильнее.
const LIKELY_DB: f32 = -42.0;
/// Первые «с», «ш», «х» RNNoise за речь почти не считает, но и ноль, как на стуке, не выдаёт.
const CONSONANT: f32 = 0.02;
const CONSONANT_DB: f32 = -38.0;
/// Сколько кадров держать открытыми после речи, чтобы не резать паузы внутри фразы...
const HOLD: u32 = 20;
/// ...и после звука, который речью так и не подтвердился.
const SHORT_HOLD: u32 = 8;
/// За сколько кадров потом затихает.
const FADE: f32 = 12.0;

/// Ворота: между фразами полная тишина. Шумодав оставляет в паузах хвосты щелчков и дыхания.
///
/// Звук до шумодава мы слышим раньше, чем он выходит из сети, поэтому успеваем открыться к началу
/// слова. Громкие клавиши обманывают один детектор, но почти никогда оба сразу.
pub struct Gate {
    before: Box<DenoiseState<'static>>,
    after: Box<DenoiseState<'static>>,
    /// Кадров с тех пор, как до шумодава была слышна речь или что-то похожее на согласную.
    since_speech: u32,
    since_consonant: u32,
    /// Сколько ещё кадров держать открытыми.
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

    /// `lead`: на сколько кадров `input` опережает `clean`.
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
        // Плавно внутри кадра, иначе на стыках щёлкает.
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

    /// Гласная: гармоники основного тона, выделенные формантами, со слогами и живой интонацией.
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
        // Глухой шум вентилятора: на ровном белом RNNoise сам нестабилен.
        let mut quiet = noise(0.005, 200);
        let mut low = 0.0;
        for x in quiet.iter_mut().flatten() {
            low += (*x - low) * 0.1;
            *x = low;
        }
        assert!(pass(&mut gate, &quiet) < 0.01, "фон до речи");
        let voice = voice(200);
        assert!(pass(&mut gate, &voice[..50]) > 0.5, "начало речи");
        assert!(pass(&mut gate, &voice[50..]) > 0.99, "речь");
        pass(&mut gate, &quiet[..60]);
        assert!(pass(&mut gate, &quiet[60..]) < 0.01, "фон после речи");
    }
}
