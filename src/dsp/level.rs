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

/// Средняя громкость речи, к которой приводим любой микрофон.
const TARGET_DB: f32 = -23.0;
const MIN_GAIN_DB: f32 = -12.0;
const MAX_GAIN_DB: f32 = 40.0;
/// Пока голоса не было: лучше чуть громко, чем шумодав примет тихий голос за шум.
const START_GAIN_DB: f32 = 15.0;
/// Сколько кадров речи помним: около двух секунд.
const MEMORY: f32 = 200.0;

/// Автогромкость. Стоит до шумодава: тихий голос он глушит почти полностью.
///
/// Громкость меряем только там, где RNNoise слышит речь, поэтому клавиатура её не сбивает.
pub struct Level {
    params: LevelParams,
    voice: Box<DenoiseState<'static>>,
    level_db: f32,
    heard: f32,
    /// Уровень фона: сразу падает до самого тихого кадра и медленно ползёт вверх.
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

    /// Учитывает кадр речи. Первые кадры весят больше, чтобы подстроиться с первого слова.
    fn hear(&mut self, frame_db: f32) {
        self.heard = (self.heard + 1.0).min(MEMORY);
        // Среднее в децибелах: редкий громкий удар его почти не сдвигает.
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
        // Ровное шипение RNNoise иногда принимает за речь, поэтому речь должна быть громче фона.
        if speech > 0.7 && frame_db > self.floor_db + 10.0 {
            self.hear(frame_db);
        }
        // Плавно внутри кадра, иначе на стыках щёлкает.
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

/// До 0,7 не трогает, выше плавно прижимает к единице.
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
                "{voice_db} → {result:.1} дБ"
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
