//! Anti-aliased resampling, dual-channel (Me / Others) stereo alignment, and
//! 16-bit PCM WAV encoding, ported from Buddy's `mixer.py`.

use std::f64::consts::PI;

const FIR_TAPS: usize = 31;

/// Normalized sinc function matching NumPy's `np.sinc(x) = sin(pi*x) / (pi*x)`.
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

/// Windowed-sinc low-pass FIR filter kernel (Hamming window, normalized).
pub fn design_lowpass_fir(cutoff_ratio: f64, num_taps: usize) -> Vec<f32> {
    let taps = num_taps.max(1);
    let half = (taps - 1) as f64 / 2.0;
    let mut h = Vec::with_capacity(taps);
    let mut sum = 0.0f64;
    for i in 0..taps {
        let n = i as f64 - half;
        let s = sinc(2.0 * cutoff_ratio * n);
        let w = if taps > 1 {
            0.54 - 0.46 * (2.0 * PI * i as f64 / (taps - 1) as f64).cos()
        } else {
            1.0
        };
        let v = s * w;
        h.push(v);
        sum += v;
    }
    if sum != 0.0 {
        h.iter().map(|&v| (v / sum) as f32).collect()
    } else {
        h.iter().map(|&v| v as f32).collect()
    }
}

/// Mixes interleaved multi-channel samples down to mono by averaging channels.
pub fn downmix_to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 || interleaved.is_empty() {
        return interleaved.to_vec();
    }
    let frames = interleaved.len() / channels;
    let inv = 1.0 / channels as f32;
    let mut out = Vec::with_capacity(frames);
    for f in 0..frames {
        let base = f * channels;
        let sum: f32 = interleaved[base..base + channels].iter().sum();
        out.push(sum * inv);
    }
    out
}

/// Resamples mono float32 audio from `orig_sr` to `target_sr` with anti-alias
/// FIR filtering when downsampling.
pub fn resample(samples: &[f32], orig_sr: u32, target_sr: u32) -> Vec<f32> {
    if orig_sr == target_sr || samples.is_empty() || orig_sr == 0 || target_sr == 0 {
        return samples.to_vec();
    }
    let num_target = ((samples.len() as f64 / f64::from(orig_sr)) * f64::from(target_sr)) as usize;
    if num_target == 0 {
        return Vec::new();
    }

    let filtered: Vec<f32> = if target_sr < orig_sr {
        let cutoff = (f64::from(target_sr) * 0.45) / f64::from(orig_sr);
        let h = design_lowpass_fir(cutoff, FIR_TAPS);
        let pad = FIR_TAPS / 2;
        let len = samples.len();
        let at = |idx: isize| -> f32 {
            let clamped = idx.clamp(0, (len - 1) as isize) as usize;
            samples[clamped]
        };
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let mut acc = 0.0f32;
            for (k, &coeff) in h.iter().enumerate() {
                acc += at(i as isize + k as isize - pad as isize) * coeff;
            }
            out.push(acc);
        }
        out
    } else {
        samples.to_vec()
    };

    // Integer decimation fast path (e.g. 48 kHz -> 16 kHz is factor 3).
    if orig_sr.is_multiple_of(target_sr) {
        let ratio = (orig_sr / target_sr) as usize;
        if filtered.len() >= ratio {
            return filtered.iter().step_by(ratio).take(num_target).copied().collect();
        }
    }

    if num_target == 1 || filtered.len() == 1 {
        return vec![filtered[0]; num_target];
    }

    let last = (filtered.len() - 1) as f64;
    let denom = (num_target - 1) as f64;
    let mut out = Vec::with_capacity(num_target);
    for i in 0..num_target {
        let pos = (i as f64 / denom) * last;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(filtered.len() - 1);
        let frac = (pos - lo as f64) as f32;
        out.push(filtered[lo] * (1.0 - frac) + filtered[hi] * frac);
    }
    out
}

/// Resamples mic and speaker mono buffers to `target_sr`, zero-pads the shorter
/// one to match, and packs them into stereo pairs `[mic ("Me"), speaker ("Others")]`.
pub fn mix_and_standardize(
    mic_samples: &[f32],
    mic_sr: u32,
    speaker_samples: &[f32],
    speaker_sr: u32,
    target_sr: u32,
) -> Vec<[f32; 2]> {
    let mic = resample(mic_samples, mic_sr, target_sr);
    let spk = resample(speaker_samples, speaker_sr, target_sr);
    let max_len = mic.len().max(spk.len());
    if max_len == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(max_len);
    for i in 0..max_len {
        let l = mic.get(i).copied().unwrap_or(0.0);
        let r = spk.get(i).copied().unwrap_or(0.0);
        out.push([l, r]);
    }
    out
}

/// Encodes stereo float32 samples (`[-1.0, 1.0]`) as a standard 16-bit PCM RIFF WAV.
pub fn encode_wav_stereo(samples: &[[f32; 2]], sample_rate: u32) -> Vec<u8> {
    if samples.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * u32::from(block_align);
    let data_bytes = (samples.len() * usize::from(block_align)) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);

    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());

    for &[l, r] in samples {
        let ql = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
        let qr = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
        buf.extend_from_slice(&ql.to_le_bytes());
        buf.extend_from_slice(&qr.to_le_bytes());
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsampling_48khz_to_16khz_produces_exact_one_third_length() {
        let input = vec![0.25f32; 48_000];
        let out = resample(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!((out[8_000] - 0.25).abs() < 1e-4);
    }

    #[test]
    fn downmix_averages_channels_into_mono() {
        let stereo = [1.0, 0.0, 0.5, 0.5, -1.0, 1.0];
        assert_eq!(downmix_to_mono(&stereo, 2), vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn mix_and_standardize_puts_mic_on_left_and_speaker_on_right_with_zero_padding() {
        let mic = vec![0.5f32; 16_000];
        let spk = vec![0.25f32; 24_000]; // 0.5s at 48 kHz -> 8000 samples at 16 kHz
        let mixed = mix_and_standardize(&mic, 16_000, &spk, 48_000, 16_000);
        assert_eq!(mixed.len(), 16_000);
        assert!((mixed[100][0] - 0.5).abs() < 1e-4);
        assert!((mixed[100][1] - 0.25).abs() < 1e-4);
        assert_eq!(mixed[12_000][1], 0.0);
    }

    #[test]
    fn wav_encoder_writes_valid_16bit_stereo_header_and_payload() {
        let samples = [[0.0, 1.0], [-1.0, 0.5]];
        let wav = encode_wav_stereo(&samples, 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 2 * 4);
        let ch = u16::from_le_bytes([wav[22], wav[23]]);
        let sr = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
        assert_eq!((ch, sr), (2, 16_000));
        let first_r = i16::from_le_bytes([wav[46], wav[47]]);
        assert_eq!(first_r, 32767);
    }
}
