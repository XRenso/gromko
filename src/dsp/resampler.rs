/// Потоковый ресемплер (кубическая интерполяция Эрмита), для голоса хватает с запасом.
///
/// `step`: сколько входных отсчётов приходится на один выходной. Его можно менять на ходу,
/// этим движок подстраивается под разный ход часов у двух устройств.
#[derive(Default)]
pub struct Resampler {
    h: [f32; 4],
    pos: f32,
}

impl Resampler {
    /// Подаёт один входной отсчёт и отдаёт получившиеся выходные.
    pub fn push(&mut self, x: f32, step: f32, mut out: impl FnMut(f32)) {
        self.shift(x);
        while self.pos < 1.0 {
            out(self.interpolate());
            self.pos += step;
        }
        self.pos -= 1.0;
    }

    /// Берёт один выходной отсчёт, забирая входные через `next` по мере надобности.
    pub fn pull(&mut self, step: f32, mut next: impl FnMut() -> f32) -> f32 {
        self.pos += step;
        while self.pos >= 1.0 {
            self.pos -= 1.0;
            self.shift(next());
        }
        self.interpolate()
    }

    fn shift(&mut self, x: f32) {
        self.h = [self.h[1], self.h[2], self.h[3], x];
    }

    fn interpolate(&self) -> f32 {
        let [a, b, c, d] = self.h;
        let t = self.pos;
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn wave(n: usize, rate: f32) -> f32 {
        (TAU * 1000.0 * n as f32 / rate).sin()
    }

    #[test]
    fn unit_step_is_a_delay() {
        let mut r = Resampler::default();
        let mut out = vec![];
        for i in 0..100 {
            r.push(i as f32, 1.0, |y| out.push(y));
        }
        assert_eq!(out.len(), 100);
        assert_eq!(out[50], 48.0);
    }

    #[test]
    fn keeps_pitch_and_level_when_converting_44100() {
        let (from, to) = (44_100.0, 48_000.0);
        let mut pushed = vec![];
        let mut r = Resampler::default();
        for i in 0..44_100 {
            r.push(wave(i, from), from / to, |y| pushed.push(y));
        }
        let mut i = 0;
        let mut r = Resampler::default();
        let pulled: Vec<f32> = (0..48_000)
            .map(|_| {
                r.pull(from / to, || {
                    i += 1;
                    wave(i, from)
                })
            })
            .collect();
        for out in [pushed, pulled] {
            assert!(out.len().abs_diff(48_000) <= 2);
            let crossings = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            assert!(crossings.abs_diff(1000) <= 2, "{crossings} Гц");
            let rms = (out.iter().map(|x| x * x).sum::<f32>() / out.len() as f32).sqrt();
            assert!((rms - 0.707).abs() < 0.01);
        }
    }
}
