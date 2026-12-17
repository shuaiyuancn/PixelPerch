//! Voice Activity Detection (energy RMS dBFS + Zero-Crossing Rate) and
//! sliding-window speech segmentation, ported from Buddy.

/// Default silence cutoff in dBFS (Buddy `vad.py`).
pub const DEFAULT_ENERGY_THRESHOLD_DB: f64 = -45.0;
/// Minimum cumulative speech duration in a buffer to count as speech.
pub const DEFAULT_MIN_SPEECH_SEC: f64 = 0.5;
/// Sub-frame duration in milliseconds for temporal energy/ZCR analysis.
pub const DEFAULT_FRAME_MS: u32 = 30;
/// Standard processing sample rate (Hz).
pub const TARGET_SAMPLE_RATE: u32 = 16_000;
/// Default sliding window duration (seconds) sent to Gemini.
pub const DEFAULT_WINDOW_SEC: usize = 60;
/// Default overlap kept between consecutive windows (seconds).
pub const DEFAULT_OVERLAP_SEC: usize = 3;
/// Seconds of silence before real-time speech indicator turns back to listening.
pub const DEFAULT_HANGOVER_STEPS: u32 = 3;

const ZCR_MIN: f64 = 0.01;
const ZCR_MAX: f64 = 0.85;

/// Frame-level RMS + ZCR Voice Activity Detector.
#[derive(Clone, Copy, Debug)]
pub struct VoiceActivityDetector {
    pub energy_threshold_db: f64,
    pub min_speech_duration_sec: f64,
    pub frame_duration_ms: u32,
}

impl Default for VoiceActivityDetector {
    fn default() -> Self {
        Self {
            energy_threshold_db: DEFAULT_ENERGY_THRESHOLD_DB,
            min_speech_duration_sec: DEFAULT_MIN_SPEECH_SEC,
            frame_duration_ms: DEFAULT_FRAME_MS,
        }
    }
}

/// Root Mean Square energy in dBFS (`-100.0` for empty or digital silence).
pub fn calculate_rms_db(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return -100.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let mean_square = sum_sq / samples.len() as f64;
    if mean_square <= 1e-12 {
        return -100.0;
    }
    let rms = mean_square.sqrt();
    20.0 * rms.max(1e-5).log10()
}

/// Zero-Crossing Rate of a mono frame (`0.0` for fewer than 2 samples).
pub fn calculate_zcr(samples: &[f32]) -> f64 {
    if samples.len() < 2 {
        return 0.0;
    }
    let sign = |x: f32| -> i32 {
        if x > 0.0 {
            1
        } else if x < 0.0 {
            -1
        } else {
            0
        }
    };
    let mut diffs = 0i32;
    let mut prev = sign(samples[0]);
    for &s in &samples[1..] {
        let cur = sign(s);
        diffs += (cur - prev).abs();
        prev = cur;
    }
    (f64::from(diffs) / 2.0) / samples.len() as f64
}

impl VoiceActivityDetector {
    /// True if `samples` contains at least `min_speech_duration_sec` of speech-like frames.
    pub fn is_speech_present_mono(&self, samples: &[f32], sample_rate: u32) -> bool {
        if samples.is_empty() || sample_rate == 0 {
            return false;
        }
        let frame_size = (f64::from(sample_rate) * (f64::from(self.frame_duration_ms) / 1000.0)) as usize;
        if frame_size == 0 || samples.len() < frame_size {
            return calculate_rms_db(samples) > self.energy_threshold_db;
        }
        let num_frames = samples.len() / frame_size;
        let mut speech_frames = 0usize;
        for i in 0..num_frames {
            let frame = &samples[i * frame_size..(i + 1) * frame_size];
            if calculate_rms_db(frame) > self.energy_threshold_db {
                let zcr = calculate_zcr(frame);
                if (ZCR_MIN..=ZCR_MAX).contains(&zcr) {
                    speech_frames += 1;
                }
            }
        }
        let detected_sec = speech_frames as f64 * (f64::from(self.frame_duration_ms) / 1000.0);
        detected_sec >= self.min_speech_duration_sec
    }

    /// Evaluates each channel independently; speech on either channel triggers detection.
    pub fn is_speech_present_stereo(&self, samples: &[[f32; 2]], sample_rate: u32) -> bool {
        if samples.is_empty() {
            return false;
        }
        let left: Vec<f32> = samples.iter().map(|s| s[0]).collect();
        if self.is_speech_present_mono(&left, sample_rate) {
            return true;
        }
        let right: Vec<f32> = samples.iter().map(|s| s[1]).collect();
        self.is_speech_present_mono(&right, sample_rate)
    }
}

/// Result of feeding one step of standardized stereo audio into `Segmenter`.
#[derive(Debug, PartialEq)]
pub struct StepOutcome {
    /// True when real-time speech is active (including hangover).
    pub speech_active: bool,
    /// Complete speech windows ready to encode and upload.
    pub segments: Vec<Vec<[f32; 2]>>,
}

/// Sliding-window segmenter with overlap and speech hangover, ported from
/// Buddy's `AudioStreamHandler`.
pub struct Segmenter {
    sample_rate: u32,
    window_samples: usize,
    overlap_samples: usize,
    hangover_steps: u32,
    vad: VoiceActivityDetector,
    buffer: Vec<[f32; 2]>,
    /// Leading samples in `buffer` that were already uploaded as the overlap of the previous window.
    sent_prefix: usize,
    speech_active: bool,
    hangover_left: u32,
}

impl Segmenter {
    pub fn new(sample_rate: u32, window_sec: usize, overlap_sec: usize, vad: VoiceActivityDetector) -> Self {
        let sr = sample_rate.max(1) as usize;
        let window_samples = (window_sec.max(1)) * sr;
        let overlap_samples = (overlap_sec * sr).min(window_samples.saturating_sub(1));
        Self {
            sample_rate: sample_rate.max(1),
            window_samples,
            overlap_samples,
            hangover_steps: DEFAULT_HANGOVER_STEPS,
            vad,
            buffer: Vec::new(),
            sent_prefix: 0,
            speech_active: false,
            hangover_left: 0,
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(
            TARGET_SAMPLE_RATE,
            DEFAULT_WINDOW_SEC,
            DEFAULT_OVERLAP_SEC,
            VoiceActivityDetector::default(),
        )
    }

    /// Discards buffered audio and resets live speech state (used on pause/resume/stall).
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.sent_prefix = 0;
        self.speech_active = false;
        self.hangover_left = 0;
    }

    /// Returns any buffered partial window that contains speech after the
    /// already-sent overlap, and leaves the segmenter reset.
    pub fn flush(&mut self) -> Option<Vec<[f32; 2]>> {
        let buf = std::mem::take(&mut self.buffer);
        let sent = self.sent_prefix.min(buf.len());
        self.reset();
        let new_part = &buf[sent..];
        if new_part.is_empty() || !self.vad.is_speech_present_stereo(new_part, self.sample_rate) {
            return None;
        }
        Some(buf)
    }

    /// Appends a standardized stereo chunk, updates the live speech indicator,
    /// and emits any complete windows that contain speech.
    pub fn feed(&mut self, chunk: &[[f32; 2]]) -> StepOutcome {
        if !chunk.is_empty() {
            let chunk_has_speech = self.vad.is_speech_present_stereo(chunk, self.sample_rate);
            if chunk_has_speech {
                self.hangover_left = self.hangover_steps;
                self.speech_active = true;
            } else if self.hangover_left > 0 {
                self.hangover_left -= 1;
            } else {
                self.speech_active = false;
            }
            self.buffer.extend_from_slice(chunk);
        }

        let mut segments = Vec::new();
        while self.buffer.len() >= self.window_samples {
            let window = self.buffer[..self.window_samples].to_vec();
            let advance = (self.window_samples - self.overlap_samples).max(1);
            self.buffer.drain(..advance);
            if self.vad.is_speech_present_stereo(&window, self.sample_rate) {
                self.sent_prefix = self.window_samples - advance;
                segments.push(window);
            } else {
                self.sent_prefix = self.sent_prefix.saturating_sub(advance);
            }
        }

        StepOutcome {
            speech_active: self.speech_active,
            segments,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn sine_wave(freq_hz: f32, duration_sec: f32, sr: u32, amp: f32) -> Vec<f32> {
        let n = (duration_sec * sr as f32) as usize;
        (0..n)
            .map(|i| (2.0 * PI * freq_hz * i as f32 / sr as f32).sin() * amp)
            .collect()
    }

    #[test]
    fn digital_silence_and_dc_offset_are_not_detected_as_speech() {
        let vad = VoiceActivityDetector::default();
        let silence = vec![0.0f32; 16_000];
        assert_eq!(calculate_rms_db(&silence), -100.0);
        assert!(!vad.is_speech_present_mono(&silence, 16_000));

        // Pure DC offset has high energy but zero crossings (ZCR = 0) so VAD rejects it.
        let dc = vec![0.5f32; 16_000];
        assert!(calculate_rms_db(&dc) > vad.energy_threshold_db);
        assert_eq!(calculate_zcr(&dc), 0.0);
        assert!(!vad.is_speech_present_mono(&dc, 16_000));
    }

    #[test]
    fn ultrasonic_alternating_noise_is_filtered_out_by_zcr() {
        let vad = VoiceActivityDetector::default();
        let nyquist: Vec<f32> = (0..16_000).map(|i| if i % 2 == 0 { 0.4 } else { -0.4 }).collect();
        assert!(calculate_zcr(&nyquist) > ZCR_MAX);
        assert!(!vad.is_speech_present_mono(&nyquist, 16_000));
    }

    #[test]
    fn voice_band_signal_longer_than_minimum_duration_counts_as_speech() {
        let vad = VoiceActivityDetector::default();
        let voice = sine_wave(440.0, 1.0, 16_000, 0.3);
        assert!(vad.is_speech_present_mono(&voice, 16_000));

        // Shorter than 0.5s cumulative speech does not trigger detection.
        let mut brief = vec![0.0f32; 16_000];
        let burst = sine_wave(440.0, 0.2, 16_000, 0.3);
        brief[..burst.len()].copy_from_slice(&burst);
        assert!(!vad.is_speech_present_mono(&brief, 16_000));
    }

    #[test]
    fn stereo_vad_triggers_when_speech_is_only_on_the_speaker_channel() {
        let vad = VoiceActivityDetector::default();
        let tone = sine_wave(440.0, 1.0, 16_000, 0.3);
        let stereo: Vec<[f32; 2]> = tone.into_iter().map(|s| [0.0, s]).collect();
        assert!(vad.is_speech_present_stereo(&stereo, 16_000));
    }

    #[test]
    fn segmenter_emits_speech_windows_with_overlap_and_drops_silent_windows() {
        let mut seg = Segmenter::new(16_000, 3, 1, VoiceActivityDetector::default());
        let silent_sec = vec![[0.0f32; 2]; 16_000];
        let speech_sec: Vec<[f32; 2]> = sine_wave(440.0, 1.0, 16_000, 0.3)
            .into_iter()
            .map(|s| [s, 0.0])
            .collect();

        // Three silent seconds complete one window, which VAD discards.
        assert!(seg.feed(&silent_sec).segments.is_empty());
        assert!(seg.feed(&silent_sec).segments.is_empty());
        let out = seg.feed(&silent_sec);
        assert!(!out.speech_active);
        assert!(out.segments.is_empty());

        // 1s overlap remains; feeding 2 more seconds (one with speech) completes the next window.
        let out = seg.feed(&speech_sec);
        assert!(out.speech_active);
        assert!(out.segments.is_empty());

        let out = seg.feed(&silent_sec);
        assert!(out.speech_active, "hangover keeps speech_active true briefly after speech");
        assert_eq!(out.segments.len(), 1);
        assert_eq!(out.segments[0].len(), 3 * 16_000);
    }

    #[test]
    fn speech_activity_clears_after_hangover_steps_of_silence() {
        let mut seg = Segmenter::new(16_000, 60, 3, VoiceActivityDetector::default());
        let silent_sec = vec![[0.0f32; 2]; 16_000];
        let speech_sec: Vec<[f32; 2]> = sine_wave(440.0, 1.0, 16_000, 0.3)
            .into_iter()
            .map(|s| [s, 0.0])
            .collect();

        assert!(seg.feed(&speech_sec).speech_active);
        for _ in 0..DEFAULT_HANGOVER_STEPS {
            assert!(seg.feed(&silent_sec).speech_active);
        }
        assert!(!seg.feed(&silent_sec).speech_active);
    }

    #[test]
    fn flush_returns_partial_window_with_speech_and_drops_silence() {
        let silent_sec = vec![[0.0f32; 2]; 16_000];
        let speech_sec: Vec<[f32; 2]> = sine_wave(440.0, 1.0, 16_000, 0.3)
            .into_iter()
            .map(|s| [s, 0.0])
            .collect();

        let mut seg = Segmenter::new(16_000, 5, 1, VoiceActivityDetector::default());
        seg.feed(&silent_sec);
        seg.feed(&speech_sec);
        let flushed = seg.flush().expect("partial window with speech is returned");
        assert_eq!(flushed.len(), 2 * 16_000);
        assert_eq!(seg.flush(), None, "a second flush gives None");

        // Silence-only partial window gives None.
        seg.feed(&silent_sec);
        seg.feed(&silent_sec);
        assert_eq!(seg.flush(), None);
    }

    #[test]
    fn flush_skips_already_sent_overlap_but_includes_it_when_new_speech_follows() {
        let silent_sec = vec![[0.0f32; 2]; 16_000];
        let speech_sec: Vec<[f32; 2]> = sine_wave(440.0, 1.0, 16_000, 0.3)
            .into_iter()
            .map(|s| [s, 0.0])
            .collect();

        // 3 s window, 1 s overlap: feed [silence, silence, speech] -> emitted, 1 s speech remains as sent overlap.
        let mut seg = Segmenter::new(16_000, 3, 1, VoiceActivityDetector::default());
        seg.feed(&silent_sec);
        seg.feed(&silent_sec);
        assert_eq!(seg.feed(&speech_sec).segments.len(), 1);
        // Only silence after the already-sent overlap -> flush returns None.
        seg.feed(&silent_sec);
        assert_eq!(seg.flush(), None);

        // Same setup, but new speech arrives after the overlap -> flush returns overlap + new speech.
        let mut seg = Segmenter::new(16_000, 3, 1, VoiceActivityDetector::default());
        seg.feed(&silent_sec);
        seg.feed(&silent_sec);
        assert_eq!(seg.feed(&speech_sec).segments.len(), 1);
        seg.feed(&speech_sec);
        let flushed = seg.flush().expect("new speech after overlap triggers flush");
        assert_eq!(flushed.len(), 2 * 16_000, "flushed buffer includes the overlap");
        assert_eq!(seg.flush(), None, "second flush after reset gives None");
    }
}
