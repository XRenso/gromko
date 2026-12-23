use super::{DspParams, FRAME, Frame, Processor, gate::Gate};
use anyhow::Result;
use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};
use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};

/// Какой нейросетью чистить. Смена модели пересоздаёт цепочку: загрузка не для аудиопотока.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DenoiseModel {
    /// RNNoise: почти бесплатный, ровный шум убирает, щелчки поверх речи пропускает.
    Light,
    /// DeepFilterNet3: дороже и с большей задержкой, зато давит клавиатуру и мышь.
    #[default]
    Strong,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DenoiseParams {
    pub enabled: bool,
    pub model: DenoiseModel,
    /// 0: исходный звук, 1: полностью очищенный.
    pub strength: f32,
    /// Полная тишина между фразами.
    pub gate: bool,
}

impl Default for DenoiseParams {
    fn default() -> Self {
        Self {
            enabled: true,
            model: DenoiseModel::default(),
            strength: 1.0,
            gate: true,
        }
    }
}

enum Network {
    Light(Box<DenoiseState<'static>>),
    Strong(Box<DfTract>),
}

impl Network {
    fn load(model: DenoiseModel) -> Result<Self> {
        Ok(match model {
            DenoiseModel::Light => Self::Light(DenoiseState::new()),
            DenoiseModel::Strong => {
                // По умолчанию сеть на чистом голосе пропускает самый точный этап (выше 20 дБ) и
                // заметно его портит. Порогом 35 дБ этап включён всегда.
                let params = RuntimeParams::default_with_ch(1).with_thresholds(-15.0, 35.0, 35.0);
                let net = DfTract::new(DfParams::default(), &params)?;
                anyhow::ensure!(
                    net.hop_size == FRAME && net.ch == 1,
                    "неожиданный формат модели"
                );
                Self::Strong(Box::new(net))
            }
        })
    }

    /// На сколько отсчётов сеть задерживает звук.
    fn delay(&self) -> usize {
        match self {
            Self::Light(_) => FRAME,
            Self::Strong(net) => net.delay(),
        }
    }

    fn process(&mut self, input: &Frame) -> Frame {
        let mut out = [0.0; FRAME];
        match self {
            Self::Light(net) => {
                // RNNoise ждёт масштаб 16-битного звука.
                const SCALE: f32 = 32767.0;
                net.process_frame(&mut out, &input.map(|x| x * SCALE));
                out.map(|x| x / SCALE)
            }
            Self::Strong(net) => {
                let ok = ArrayView2::from_shape((1, FRAME), input)
                    .ok()
                    .zip(ArrayViewMut2::from_shape((1, FRAME), &mut out).ok())
                    .is_some_and(|(noisy, clean)| net.process(noisy, clean).is_ok());
                // Сбой сети не повод замолчать.
                if ok { out } else { *input }
            }
        }
    }
}

pub struct Denoise {
    params: DenoiseParams,
    network: Network,
    gate: Gate,
    /// Исходный звук, задержанный так же, как очищенный: иначе смесь звучала бы «гребёнкой».
    dry: Box<[f32]>,
    dry_pos: usize,
}

impl Denoise {
    pub fn new(model: DenoiseModel) -> Result<Self> {
        let network = Network::load(model)?;
        Ok(Self {
            params: DenoiseParams::default(),
            dry: vec![0.0; network.delay()].into(),
            dry_pos: 0,
            gate: Gate::new(),
            network,
        })
    }
}

impl Processor for Denoise {
    fn set_params(&mut self, params: &DspParams) {
        self.params = params.denoise;
    }

    fn delay(&self) -> usize {
        if self.params.enabled {
            self.network.delay()
        } else {
            0
        }
    }

    fn process(&mut self, frame: &mut Frame) {
        if !self.params.enabled {
            return;
        }
        // Битые отсчёты испортили бы память сети навсегда.
        let input = frame.map(|x| {
            if x.is_finite() {
                x.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        });
        let mut wet = self.network.process(&input);
        if self.params.gate {
            let lead = self.network.delay() / FRAME;
            self.gate.process(&input, &mut wet, lead);
        }
        let k = self.params.strength.clamp(0.0, 1.0);
        for ((out, wet), x) in frame.iter_mut().zip(wet).zip(input) {
            let dry = std::mem::replace(&mut self.dry[self.dry_pos], x);
            self.dry_pos = (self.dry_pos + 1) % self.dry.len();
            *out = dry + (wet - dry) * k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;

    const MODELS: [DenoiseModel; 2] = [DenoiseModel::Light, DenoiseModel::Strong];

    fn params(model: DenoiseModel, strength: f32) -> DspParams {
        let mut p = DspParams {
            denoise: DenoiseParams {
                enabled: true,
                model,
                strength,
                gate: false, // проверяем саму сеть
            },
            ..Default::default()
        };
        p.level.enabled = false;
        p
    }

    /// RNNoise привыкает к шуму несколько секунд, поэтому гоняем 12 и смотрим вторую половину.
    /// Чистый белый шум не проверяем: на нём RNNoise сам нестабилен, а в комнатах такого не бывает.
    #[test]
    fn removes_fan_noise() {
        for model in MODELS {
            let mut fan = noise(0.05, 1200);
            let mut low = 0.0;
            for x in fan.iter_mut().flatten() {
                low += (*x - low) * 0.1;
                *x = low * 4.0;
            }
            let before = rms(&fan[600..]);
            let db = 20.0 * (rms(&run(&params(model, 1.0), fan)) / before).log10();
            assert!(db < -25.0, "{model:?}: шум снизился только на {db:.1} дБ");
        }
    }

    #[test]
    fn zero_strength_is_pure_delay() {
        for model in MODELS {
            let input = noise(0.3, 20);
            let delay = Denoise::new(model).unwrap().network.delay();
            let out = run(&params(model, 0.0), input.clone()).concat();
            let flat = input.concat();
            for (i, y) in out.iter().enumerate() {
                assert!((y - flat[10 * FRAME + i - delay]).abs() < 1e-4, "{model:?}");
            }
        }
    }

    /// Если задержка сухого сигнала неверна, частичная сила даст «гребёнку».
    #[test]
    fn network_delay_is_correct() {
        for model in MODELS {
            let mut net = Network::load(model).unwrap();
            if let Network::Strong(net) = &mut net {
                net.set_atten_lim(6.0); // иначе сеть удалит тестовый шум целиком и сравнивать нечего
            }
            let flat = noise(0.3, 20);
            let out: Vec<f32> = flat.iter().flat_map(|f| net.process(f)).collect();
            let flat = flat.concat();
            let corr = |lag: usize| -> f32 {
                (FRAME * 5..flat.len())
                    .map(|i| out[i] * flat[i - lag])
                    .sum()
            };
            let best = (0..FRAME * 4)
                .max_by(|&a, &b| corr(a).total_cmp(&corr(b)))
                .unwrap();
            assert!(
                best.abs_diff(net.delay()) <= 2,
                "{model:?}: {best}, ждали {}",
                net.delay()
            );
        }
    }
}
