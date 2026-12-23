use super::{DspParams, Frame, Processor, SAMPLE_RATE};

/// A circular delay.
struct Delay {
    line: Box<[f32]>,
    at: usize,
}

impl Delay {
    fn new(len: usize) -> Self {
        Self {
            line: vec![0.0; len].into(),
            at: 0,
        }
    }

    fn read(&self) -> f32 {
        self.line[self.at]
    }

    fn write(&mut self, x: f32) {
        // A fading tail must not turn into denormal numbers: they slow the processor down.
        self.line[self.at] = if x.abs() < 1e-15 { 0.0 } else { x };
        self.at = (self.at + 1) % self.line.len();
    }
}

/// Echo and room. They stand after the "old microphone": the room hears the reflections, not it.
pub struct Space {
    echo: f32,
    room: f32,
    repeat: Delay,
    /// Dulls the top of every repeat, as in real life.
    repeat_low: f32,
    combs: [(Delay, f32); 6],
    diffusers: [Delay; 2],
}

impl Space {
    pub fn new() -> Self {
        let ms = |ms: f32| Delay::new((ms / 1000.0 * SAMPLE_RATE as f32) as usize);
        Self {
            echo: 0.0,
            room: 0.0,
            repeat: ms(260.0),
            repeat_low: 0.0,
            // Lengths without common divisors, or the room rings.
            combs: [25.3, 26.9, 29.0, 30.7, 32.2, 33.8].map(|t| (ms(t), 0.0)),
            diffusers: [12.6, 10.0].map(ms),
        }
    }

    fn reverb(&mut self, x: f32) -> f32 {
        let feedback = 0.7 + 0.2 * self.room;
        let mut sum = 0.0;
        for (delay, low) in &mut self.combs {
            let y = delay.read();
            *low += (y - *low) * 0.6;
            delay.write(x + *low * feedback);
            sum += y;
        }
        let mut y = sum / 6.0;
        for delay in &mut self.diffusers {
            let old = delay.read();
            delay.write(y + old * 0.5);
            y = old - y * 0.5;
        }
        y
    }
}

impl Processor for Space {
    fn set_params(&mut self, params: &DspParams) {
        let voice = params.active().voice;
        self.echo = voice.echo.clamp(0.0, 1.0);
        self.room = voice.room.clamp(0.0, 1.0);
    }

    fn process(&mut self, frame: &mut Frame) {
        if self.echo > 0.0 {
            for x in frame.iter_mut() {
                let y = self.repeat.read();
                self.repeat_low += (y - self.repeat_low) * 0.4;
                self.repeat
                    .write(*x + self.repeat_low * (0.25 + 0.4 * self.echo));
                *x += y * 0.7 * self.echo;
            }
        }
        if self.room > 0.0 {
            for x in frame {
                let wet = self.reverb(*x);
                *x = *x * (1.0 - 0.4 * self.room) + wet * 1.4 * self.room;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Chain, FRAME, VoiceParams, test_util::*};

    /// Loudness of the tail `ms` after a short sound.
    fn tail(voice: VoiceParams, ms: usize) -> f32 {
        let mut chain = Chain::new(&only(voice)).unwrap();
        for mut f in sine(500.0, 0.5, 5) {
            chain.process(&mut f);
        }
        let mut out = vec![[0.0; FRAME]; ms / 10];
        out.iter_mut().for_each(|f| chain.process(f));
        rms(&out[out.len() - 5..])
    }

    #[test]
    fn tails_ring_and_then_die() {
        for voice in [
            VoiceParams {
                echo: 1.0,
                ..Default::default()
            },
            VoiceParams {
                room: 1.0,
                ..Default::default()
            },
        ] {
            assert!(tail(voice, 260) > 0.005, "{voice:?}");
            assert!(tail(voice, 8000) < 0.0005, "{voice:?}");
        }
        assert_eq!(tail(VoiceParams::default(), 260), 0.0);
    }
}
