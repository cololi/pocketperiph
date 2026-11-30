use crate::audio::SAMPLE_RATE;
use std::f64::consts::TAU;

pub(super) const RATE: usize = SAMPLE_RATE as usize / 4;
pub(super) const FRAME: usize = RATE / 100;

struct Filter {
    coeff: [f64; 5],
    state: [f64; 2],
}

impl Filter {
    fn new(hz: f64, high: bool) -> Self {
        let angle = TAU * hz / f64::from(SAMPLE_RATE);
        let alpha = angle.sin() / std::f64::consts::SQRT_2;
        let sign = if high { -1. } else { 1. };
        let gain = (1. - sign * angle.cos()) / 2.;
        Self {
            coeff: [gain, 2. * sign * gain, gain, -2. * angle.cos(), 1. - alpha]
                .map(|v| v / (1. + alpha)),
            state: [0.; 2],
        }
    }
    fn next(&mut self, input: f64) -> f64 {
        let [first, second, third, feedback1, feedback2] = self.coeff;
        let value = first * input + self.state[0];
        self.state = [
            second * input - feedback1 * value + self.state[1],
            third * input - feedback2 * value,
        ];
        value
    }
}

pub(super) struct Decimator([Filter; 3]);

impl Default for Decimator {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Filter::new(4800., false)))
    }
}

impl Decimator {
    pub(super) fn extend(&mut self, input: &[f32], output: &mut Vec<f32>) {
        for chunk in input.as_chunks::<4>().0 {
            let mut filtered = 0.;
            for &sample in chunk {
                filtered = self
                    .0
                    .iter_mut()
                    .fold(f64::from(sample), |value, filter| filter.next(value));
            }
            output.push(filtered as f32);
        }
    }
}

pub(super) fn stimulus(mut seed: u32, pauses: bool) -> Vec<f32> {
    let mut filters = [
        Filter::new(200., true),
        Filter::new(200., true),
        Filter::new(4000., false),
        Filter::new(4000., false),
    ];
    let rate = SAMPLE_RATE as usize;
    let active = if pauses { rate * 2 } else { rate * 5 / 2 };
    let mut pcm = (0..rate * 5 / 2)
        .map(|index| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = filters.iter_mut().fold(
                f64::from(seed) / f64::from(u32::MAX) * 2. - 1.,
                |value, filter| filter.next(value),
            );
            if index >= active {
                0.
            } else {
                (noise * (0.65 - 0.35 * (TAU * 4. * index as f64 / rate as f64).cos())) as f32
            }
        })
        .collect::<Vec<_>>();
    let scale = (10f64.powf(-1.2) / power(&pcm[..active])).sqrt() as f32;
    for sample in &mut pcm {
        *sample = (*sample * scale).clamp(-1., 1.);
    }
    pcm
}

pub(super) fn power(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|sample| f64::from(*sample).powi(2))
        .sum::<f64>()
        / samples.len() as f64
}
pub(super) fn db(power: f64) -> f64 {
    10. * power.max(1e-12).log10()
}
/// ERLE of a mode from the mode-0 echo level (`baseline`), the mode's mic level during
/// far-end activity (`level`) and the mode-0 noise floor (all dBFS).
///
/// When `level` is within 3 dB of the floor the residual echo cannot be separated from
/// noise, so the result is a lower bound (`true`). The residual echo can never exceed the
/// whole output power, so `echo0 - level` is always a valid bound, where `echo0` is the
/// mode-0 echo with the floor's power removed. Modes with noise suppression can legitimately
/// output less than the mode-0 floor; clamping to the floor would understate them.
pub(super) fn erle(baseline: f64, level: f64, floor: f64) -> (f64, bool) {
    let limited = level <= floor + 3.;
    let power = |db: f64| 10f64.powf(db / 10.);
    let echo0 = if baseline > floor {
        10. * (power(baseline) - power(floor)).log10()
    } else {
        baseline
    };
    (if limited { echo0 } else { baseline } - level, limited)
}

pub(super) fn correlation(
    reference: &[f32],
    response: &[f32],
    low: isize,
    high: isize,
) -> Option<(isize, f64)> {
    let start = (-low).max(0) as usize;
    let end = reference
        .len()
        .min(response.len().checked_add_signed(-high)?);
    if end <= start + FRAME {
        return None;
    }
    let stride = ((end - start) / 600).max(1);
    let probes: Vec<_> = (start..end)
        .step_by(stride)
        .map(|idx| (idx, f64::from(reference[idx])))
        .collect();
    let energy = probes.iter().map(|(_, value)| value * value).sum::<f64>();
    if energy <= 1e-12 {
        return None;
    }
    (low..=high)
        .map(|lag| {
            let mut dot = 0.;
            let mut squared = 0.;
            for &(idx, value) in &probes {
                let other = f64::from(response[(idx as isize + lag) as usize]);
                dot += value * other;
                squared += other * other;
            }
            (lag, dot.abs() / (energy * squared).sqrt().max(1e-15))
        })
        .max_by(|left, right| left.1.total_cmp(&right.1))
}

pub(super) fn aligned<'a, T>(reference: &'a [T], mic: &'a [T], lag: isize) -> (&'a [T], &'a [T]) {
    let reference = reference.get((-lag).max(0) as usize..).unwrap_or_default();
    let mic = mic.get(lag.max(0) as usize..).unwrap_or_default();
    let len = reference.len().min(mic.len());
    (&reference[..len], &mic[..len])
}
pub(super) fn gated(reference: &[f64], mic: &[f64], lag: isize) -> Option<f64> {
    let (reference, mic) = aligned(reference, mic, lag);
    let mut total = 0.;
    let mut count = 0;
    for (known, observed) in reference.iter().zip(mic) {
        if *known > 1e-6 {
            total += observed;
            count += 1;
        }
    }
    (count > 0).then(|| db(total / f64::from(count)))
}
pub(super) fn projection(
    reference: &[f32],
    both: &[f32],
    lag: isize,
    floor: f64,
    active: impl Fn(usize) -> bool,
) -> Option<(f64, f64, f64)> {
    let (reference, both) = aligned(reference, both, lag);
    const RADIUS: usize = 20;
    let end = both.len().checked_sub(RADIUS)?;
    if end <= RADIUS {
        return None;
    }
    let corr = |shift: isize| {
        (RADIUS..end)
            .map(|idx| {
                f64::from(reference[idx]) * f64::from(both[idx.checked_add_signed(shift).unwrap()])
            })
            .sum::<f64>()
            .abs()
    };
    let [left, peak, right] = [-1, 0, 1].map(corr);
    let curvature = 2. * peak - left - right;
    let offset = if curvature > 0. {
        ((right - left) / (2. * curvature)).clamp(-0.5, 0.5)
    } else {
        0.
    };
    let weights = std::array::from_fn::<_, { 2 * RADIUS + 1 }, _>(|idx| {
        let pos = idx as f64 - RADIUS as f64;
        let angle = std::f64::consts::PI * (pos - offset);
        (if angle.abs() < 1e-12 {
            1.
        } else {
            angle.sin() / angle
        }) * (0.5 + 0.5 * (std::f64::consts::PI * pos / RADIUS as f64).cos())
    });
    let sum = weights.iter().sum::<f64>();
    let weights = weights.map(|v| v / sum);
    let mut near = 0.;
    let mut projected = 0.;
    let mut residual = 0.;
    let mut samples = 0;
    for (index, block) in reference[RADIUS..end]
        .as_chunks::<{ RATE / 10 }>()
        .0
        .iter()
        .enumerate()
    {
        let start = index * RATE / 10 + RADIUS;
        if !active(lag.max(0) as usize + start) {
            continue;
        }
        let energy = (power(block) - floor) * block.len() as f64;
        if energy <= 1e-10 {
            continue;
        }
        let mut dot = 0.;
        let mut mixed_energy = 0.;
        for (idx, &orig) in block.iter().enumerate() {
            let shifted = both[start + idx - RADIUS..=start + idx + RADIUS]
                .iter()
                .zip(&weights)
                .map(|(&sample, weight)| f64::from(sample) * weight)
                .sum::<f64>();
            dot += f64::from(orig) * shifted;
            mixed_energy += shifted * shifted;
        }
        near += energy;
        projected += dot * dot / energy;
        residual += (mixed_energy - dot * dot / energy).max(0.);
        samples += block.len();
    }
    (samples > 0).then(|| {
        (
            db(near) - db(projected),
            db(residual / samples as f64),
            db(near / samples as f64) - db(floor),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delay_and_projection() {
        let reference = stimulus(7, false);
        let lag = RATE * 87 / 1000;
        let mut mic = vec![0.; lag];
        mic.extend(reference.iter().map(|value| value * 0.707946));
        let (estimated, quality) = correlation(&reference, &mic, 0, (RATE / 5) as isize).unwrap();
        assert!(estimated.abs_diff(lag as isize) <= RATE * 2 / 1000 && quality > 0.99);
        let (loss, _, _) = projection(&reference, &mic, estimated, 0., |_| true).unwrap();
        assert!((loss - 3.).abs() < 0.5);
    }
    #[test]
    fn fractional_alignment_and_reference_noise() {
        let source = stimulus(412, false);
        let independent = stimulus(1719, false);
        let decimate = |input: &[f32]| {
            let mut result = Vec::new();
            Decimator::default().extend(input, &mut result);
            result
        };
        let clean = decimate(&source[4..]);
        let noise = decimate(&independent[4..]);
        for quarter_samples in [1, 2] {
            let shifted = decimate(&source[4 - quarter_samples..]);
            for snr in [10., 20., 100.] {
                let floor = power(&clean) * 10f64.powf(-snr / 10.);
                let scale = (floor / power(&noise)).sqrt() as f32;
                let reference = clean
                    .iter()
                    .zip(&noise)
                    .map(|(sample, noise)| sample + scale * noise)
                    .collect::<Vec<_>>();
                for expected in [0., 3.] {
                    let mixed = shifted
                        .iter()
                        .map(|sample| sample * 10f32.powf(-expected as f32 / 20.))
                        .collect::<Vec<_>>();
                    let (lag, _) = correlation(&reference, &mixed, -8, 8).unwrap();
                    let (loss, residual, measured_snr) =
                        projection(&reference, &mixed, lag, floor, |_| true).unwrap();
                    assert!(
                        (loss - expected).abs() < if expected == 0. { 0.3 } else { 0.5 },
                        "delay={quarter_samples}/4 SNR={snr} loss={loss}"
                    );
                    assert_eq!(measured_snr >= 15., snr >= 15.);
                    if snr == 100. {
                        assert!(residual < -35., "residual={residual}");
                    }
                }
            }
        }
    }
    #[test]
    fn floor_and_gating() {
        assert_eq!(erle(-20., -50., -70.), (30., false));
        let (bound, limited) = erle(-20., -61., -60.);
        assert!(limited && (bound - 41.).abs() < 0.01, "{bound}");
        // Noise suppression pushes the output below the mode-0 floor: the bound follows it.
        let (bound, limited) = erle(-47., -75.6, -68.5);
        assert!(limited && (bound - 28.57).abs() < 0.05, "{bound}");
        assert!((gated(&[0., 0.25], &[0., 1., 0.01], 1).unwrap() + 20.).abs() < 0.001);
    }
}
