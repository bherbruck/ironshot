//! 48 kHz implementation of ITU-R BS.1770, Annexes 1 and 2.
//! <https://www.itu.int/rec/R-REC-BS.1770-5-202311-I/en>

use super::{MasterError, Meter, RATE, SLICE, validate};
use glam::{DVec2, DVec4};

// Direct form II transposed, with the same coefficients for left and right.
#[derive(Default)]
struct Biquad {
    z1: DVec2,
    z2: DVec2,
}
impl Biquad {
    #[inline]
    fn filter(&mut self, x: DVec2, [b0, b1, b2, a1, a2]: [f64; 5]) -> DVec2 {
        let y = x * b0 + self.z1;
        self.z1 = x * b1 - y * a1 + self.z2;
        self.z2 = x * b2 - y * a2;
        y
    }
}

const SHELF: [f64; 5] = [
    1.53512485958697,
    -2.69169618940638,
    1.19839281085285,
    -1.69065929318241,
    0.73248077421585,
];
const HIGH_PASS: [f64; 5] = [1., -2., 1., -1.99004745483398, 0.99007225036621];

fn integrated(samples: &[[f32; 2]]) -> Option<f32> {
    const HOP: usize = RATE / 10;
    let mut shelf = Biquad::default();
    let mut high_pass = Biquad::default();
    let mut energies = Vec::with_capacity(samples.len() / HOP);
    // Run the cascaded filters continuously, then assemble overlapping
    // 400 ms measurements from four adjacent 100 ms power sums.
    for hop in samples.as_chunks::<HOP>().0 {
        let mut sum = 0.;
        for &[l, r] in hop {
            let input = DVec2::new(f64::from(l), f64::from(r));
            let weighted = high_pass.filter(shelf.filter(input, SHELF), HIGH_PASS);
            sum += weighted.length_squared();
        }
        energies.push(sum / (4 * HOP) as f64);
    }
    let gated = |threshold: f64| {
        let mut sum = 0.;
        let mut count = 0usize;
        for block in energies.windows(4) {
            let power = block.iter().sum::<f64>();
            if power > threshold {
                sum += power;
                count += 1;
            }
        }
        (count > 0).then(|| sum / count as f64)
    };
    let absolute = 10_f64.powf((-70. + 0.691) / 10.);
    let relative = gated(absolute)? * 0.1;
    let power = gated(absolute.max(relative))?;
    Some((-0.691 + 10. * power.log10()) as f32)
}

// Annex 2's four polyphase filters. Each row holds one tap for all phases,
// in exact multiples of 1/8192. Float accumulators need no input headroom.
const FIR: [DVec4; 12] = [
    DVec4::new(14., -239., -155., -68.),
    DVec4::new(90., 240., 271., 122.),
    DVec4::new(-161., -424., -477., -218.),
    DVec4::new(272., 730., 832., 390.),
    DVec4::new(-487., -1364., -1641., -838.),
    DVec4::new(1125., 3810., 6388., 7964.),
    DVec4::new(7964., 6388., 3810., 1125.),
    DVec4::new(-838., -1641., -1364., -487.),
    DVec4::new(390., 832., 730., 272.),
    DVec4::new(-218., -477., -424., -161.),
    DVec4::new(122., 271., 240., 90.),
    DVec4::new(-68., -155., -239., 14.),
];

#[inline]
fn oversampled(window: &[[f32; 2]; 12]) -> f64 {
    let mut left = DVec4::ZERO;
    let mut right = DVec4::ZERO;
    for (taps, &[l, r]) in FIR.iter().zip(window) {
        left += *taps * f64::from(l);
        right += *taps * f64::from(r);
    }
    left.abs().max(right.abs()).max_element() / 8192.0
}

pub(super) fn db(value: f64) -> f32 {
    (20. * value.log10()) as f32
}

pub(super) fn analyze(
    samples: &[[f32; 2]],
    mut envelope: Option<&mut [f64]>,
) -> Result<Meter, MasterError> {
    validate(samples)?;
    let mut sample_peak = 0_f64;
    let mut true_peak = 0_f64;
    let mut clipped_samples = 0usize;
    for (index, &[l, r]) in samples.iter().enumerate() {
        clipped_samples += usize::from(l.abs() > 1.) + usize::from(r.abs() > 1.);
        let peak = f64::from(l.abs().max(r.abs()));
        sample_peak = sample_peak.max(peak);
        if let Some(peaks) = envelope.as_deref_mut() {
            let block = &mut peaks[index / SLICE];
            *block = block.max(peak);
        }
    }
    if sample_peak > 0.0 {
        // Include both FIR tails by extending the recording with silence.
        // Interior windows borrow the input directly. Associate each peak
        // with its time in the original stream, compensating the group delay.
        for i in 0..samples.len() + 11 {
            let padded;
            let window = if (11..samples.len()).contains(&i) {
                samples[i - 11..=i].first_chunk::<12>().unwrap()
            } else {
                padded = std::array::from_fn(|j| {
                    samples
                        .get((i + j).wrapping_sub(11))
                        .copied()
                        .unwrap_or_default()
                });
                &padded
            };
            let peak = oversampled(window);
            true_peak = true_peak.max(peak);
            if let Some(peaks) = envelope.as_deref_mut() {
                let index = i.saturating_sub(6).min(samples.len() - 1);
                let block = &mut peaks[index / SLICE];
                *block = block.max(peak);
            }
        }
    }
    Ok(Meter {
        frames: samples.len(),
        integrated_lufs: integrated(samples),
        sample_peak_dbfs: db(sample_peak),
        true_peak_dbtp: db(true_peak.max(sample_peak)),
        clipped_samples,
    })
}
