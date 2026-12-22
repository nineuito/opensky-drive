//! Changes the rate of a sound without adding noise to it: the microphone's 24 kHz to the
//! 16 kHz the recogniser hears, and the voice's 44.1 kHz to the 24 kHz that is played.

use std::f64::consts::PI;

/// Input samples each output is made from.
const TAPS: usize = 48;
/// The highest pitch kept, as a part of the new rate: a little under half of it, so nothing
/// above folds back into the sound as noise.
const CUTOFF: f64 = 0.4625;

/// Converts a mono stream to a lower rate, one chunk at a time, about a millisecond late.
#[derive(Debug, Clone)]
pub struct Downsampler {
    /// The last [`TAPS`] input samples and those not used yet.
    recent: Vec<f32>,
    /// One filter for each place an output can fall between two inputs.
    filters: Vec<[f32; TAPS]>,
    /// Places the next output moves on by.
    step: usize,
    /// The place of the next output after the first of the unused inputs.
    place: usize,
}

impl Downsampler {
    /// A converter at the start of a stream. Both rates are in samples per second.
    pub fn new(from: usize, to: usize) -> Self {
        let common = greatest_common_divisor(from, to);
        let places = to / common;
        Self {
            recent: vec![0.0; TAPS],
            filters: (0..places).map(|place| filter(place, places, to as f64 / from as f64)).collect(),
            step: from / common,
            place: 0,
        }
    }

    /// Converts the next chunk. Chunk boundaries do not affect the result.
    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        self.recent.extend_from_slice(input);
        let places = self.filters.len();
        let mut output = Vec::with_capacity(input.len() * places / self.step + 1);
        while TAPS + self.place / places < self.recent.len() {
            let newest = TAPS + self.place / places;
            let samples = &self.recent[newest + 1 - TAPS..=newest];
            output.push(weigh(samples, &self.filters[self.place % places]));
            self.place += self.step;
        }
        let used = (self.place / places).min(self.recent.len() - TAPS);
        self.recent.drain(..used);
        self.place -= used * places;
        output
    }
}

/// The sum of the samples, newest last, each times its weight.
fn weigh(samples: &[f32], weights: &[f32; TAPS]) -> f32 {
    samples.iter().zip(weights.iter().rev()).map(|(sample, weight)| sample * weight).sum()
}

/// The weights of a low-pass filter for an output `place` of `places` after the newest input,
/// passing a steady level unchanged.
fn filter(place: usize, places: usize, ratio: f64) -> [f32; TAPS] {
    let middle = (TAPS as f64 - 1.0 / places as f64) / 2.0;
    let weights: [f64; TAPS] = std::array::from_fn(|index| {
        let distance = index as f64 + place as f64 / places as f64 - middle;
        let turn = 2.0 * PI * CUTOFF * ratio * distance;
        let window = 0.54 + 0.46 * (PI * distance / middle).cos();
        if turn == 0.0 { window } else { turn.sin() / turn * window }
    });
    let total: f64 = weights.iter().sum();
    weights.map(|weight| (weight / total) as f32)
}

fn greatest_common_divisor(a: usize, b: usize) -> usize {
    if b == 0 { a } else { greatest_common_divisor(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::Downsampler;
    use std::f32::consts::PI;

    const RATES: [(usize, usize); 2] = [(24_000, 16_000), (44_100, 24_000)];

    fn tone(hertz: f32, rate: usize) -> Vec<f32> {
        (0..rate).map(|at| (2.0 * PI * hertz * at as f32 / rate as f32).sin() * 0.5).collect()
    }

    fn loudness(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_second_in_gives_a_second_out() {
        for (from, to) in RATES {
            assert_eq!(Downsampler::new(from, to).process(&vec![0.0; from]).len(), to);
        }
    }

    #[test]
    fn chunk_boundaries_do_not_change_the_sound() {
        for (from, to) in RATES {
            let sound = tone(440.0, from);
            let whole = Downsampler::new(from, to).process(&sound);
            let mut pieces = Downsampler::new(from, to);
            let parts: Vec<f32> = sound.chunks(47).flat_map(|chunk| pieces.process(chunk)).collect();
            assert_eq!(whole, parts);
        }
    }

    #[test]
    fn speech_passes_and_what_would_fold_into_it_does_not() {
        for (from, to) in RATES {
            let kept = Downsampler::new(from, to).process(&tone(1_000.0, from));
            assert!((loudness(&kept[200..]) - 0.3536).abs() < 0.005, "{}", loudness(&kept[200..]));
            let folded = Downsampler::new(from, to).process(&tone(to as f32 * 0.62, from));
            assert!(loudness(&folded[200..]) < 0.002, "{}", loudness(&folded[200..]));
        }
    }

    #[test]
    fn a_tone_keeps_its_pitch() {
        for (from, to) in RATES {
            let sound = Downsampler::new(from, to).process(&tone(500.0, from));
            let rises = sound[200..].windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
            assert!((492..=497).contains(&rises), "{rises}");
        }
    }
}
