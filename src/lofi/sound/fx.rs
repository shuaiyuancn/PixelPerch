use std::f32::consts::TAU;

use super::composer::TuneConfig;
use super::rng::Rng;
use super::synth::SynthOutput;

const MELODY_DELAY_SIZE: usize = 32_768; // ~1.024s at 32 kHz (256 KB stereo)
const MELODY_DELAY_MASK: usize = MELODY_DELAY_SIZE - 1;

const WOW_DELAY_SIZE: usize = 2048; // ~64ms at 32 kHz (16 KB stereo)
const WOW_DELAY_MASK: usize = WOW_DELAY_SIZE - 1;

#[inline]
fn flush_denormal(x: f32) -> f32 {
    if x.abs() < 1e-15 { 0.0 } else { x }
}

struct CombFilter {
    buf: Box<[f32]>,
    idx: usize,
    filter_store: f32,
    feedback: f32,
    damp1: f32,
    damp2: f32,
}

impl CombFilter {
    fn new(len: usize, feedback: f32, damp: f32) -> Self {
        Self {
            buf: vec![0.0f32; len.max(1)].into_boxed_slice(),
            idx: 0,
            filter_store: 0.0,
            feedback,
            damp1: damp,
            damp2: 1.0 - damp,
        }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.filter_store = 0.0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let output = self.buf[self.idx];
        self.filter_store = flush_denormal(output * self.damp2 + self.filter_store * self.damp1);
        self.buf[self.idx] = flush_denormal(input + self.filter_store * self.feedback);
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        output
    }
}

struct AllpassFilter {
    buf: Box<[f32]>,
    idx: usize,
}

impl AllpassFilter {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0f32; len.max(1)].into_boxed_slice(),
            idx: 0,
        }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let bufout = self.buf[self.idx];
        let output = -input + bufout;
        self.buf[self.idx] = flush_denormal(input + bufout * 0.5);
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        output
    }
}

struct SmallStereoReverb {
    combs_l: [CombFilter; 4],
    combs_r: [CombFilter; 4],
    allpass_l: [AllpassFilter; 2],
    allpass_r: [AllpassFilter; 2],
    wet: f32,
}

impl SmallStereoReverb {
    fn new(sample_rate: u32) -> Self {
        let scale = (sample_rate as f32) / 44_100.0;
        let s = |n: usize| ((n as f32 * scale).round() as usize).max(16);
        let fb = 0.74;
        let damp = 0.42;
        Self {
            combs_l: [
                CombFilter::new(s(1116), fb, damp),
                CombFilter::new(s(1188), fb, damp),
                CombFilter::new(s(1277), fb, damp),
                CombFilter::new(s(1356), fb, damp),
            ],
            combs_r: [
                CombFilter::new(s(1139), fb, damp),
                CombFilter::new(s(1211), fb, damp),
                CombFilter::new(s(1300), fb, damp),
                CombFilter::new(s(1379), fb, damp),
            ],
            allpass_l: [AllpassFilter::new(s(225)), AllpassFilter::new(s(341))],
            allpass_r: [AllpassFilter::new(s(248)), AllpassFilter::new(s(364))],
            wet: 0.18,
        }
    }

    fn clear(&mut self) {
        for c in &mut self.combs_l {
            c.clear();
        }
        for c in &mut self.combs_r {
            c.clear();
        }
        for a in &mut self.allpass_l {
            a.clear();
        }
        for a in &mut self.allpass_r {
            a.clear();
        }
    }

    #[inline]
    fn process(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let mono_in = (in_l + in_r) * 0.25;
        let mut out_l = 0.0f32;
        let mut out_r = 0.0f32;
        for i in 0..4 {
            out_l += self.combs_l[i].process(mono_in);
            out_r += self.combs_r[i].process(mono_in);
        }
        for i in 0..2 {
            out_l = self.allpass_l[i].process(out_l);
            out_r = self.allpass_r[i].process(out_r);
        }
        (in_l + out_l * self.wet, in_r + out_r * self.wet)
    }
}

struct BiquadLp {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1_l: f32,
    z2_l: f32,
    z1_r: f32,
    z2_r: f32,
}

impl BiquadLp {
    fn new(cutoff_hz: f32, q: f32, sample_rate: f32) -> Self {
        let mut f = Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1_l: 0.0,
            z2_l: 0.0,
            z1_r: 0.0,
            z2_r: 0.0,
        };
        f.set_cutoff(cutoff_hz, q, sample_rate);
        f
    }

    fn set_cutoff(&mut self, cutoff_hz: f32, q: f32, sample_rate: f32) {
        let fc = cutoff_hz.clamp(400.0, sample_rate * 0.44);
        let w0 = TAU * fc / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;
        self.b0 = ((1.0 - cos_w0) * 0.5) * inv_a0;
        self.b1 = (1.0 - cos_w0) * inv_a0;
        self.b2 = self.b0;
        self.a1 = (-2.0 * cos_w0) * inv_a0;
        self.a2 = (1.0 - alpha) * inv_a0;
    }

    #[inline]
    fn process(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let out_l = self.b0 * in_l + self.z1_l;
        self.z1_l = flush_denormal(self.b1 * in_l - self.a1 * out_l + self.z2_l);
        self.z2_l = flush_denormal(self.b2 * in_l - self.a2 * out_l);

        let out_r = self.b0 * in_r + self.z1_r;
        self.z1_r = flush_denormal(self.b1 * in_r - self.a1 * out_r + self.z2_r);
        self.z2_r = flush_denormal(self.b2 * in_r - self.a2 * out_r);

        (out_l, out_r)
    }
}

/// Fast quadrature oscillator (no `sin()` per sample; uses 2-mul rotation recurrence).
struct QuadOsc {
    cos: f32,
    sin: f32,
    d_cos: f32,
    d_sin: f32,
    renorm_counter: u16,
}

impl QuadOsc {
    fn new(freq_hz: f32, sample_rate: f32, init_phase_rad: f32) -> Self {
        let w = TAU * freq_hz / sample_rate;
        Self {
            cos: init_phase_rad.cos(),
            sin: init_phase_rad.sin(),
            d_cos: w.cos(),
            d_sin: w.sin(),
            renorm_counter: 0,
        }
    }

    #[inline]
    fn next(&mut self) -> (f32, f32) {
        let nc = self.cos * self.d_cos - self.sin * self.d_sin;
        let ns = self.sin * self.d_cos + self.cos * self.d_sin;
        self.cos = nc;
        self.sin = ns;
        self.renorm_counter = self.renorm_counter.wrapping_add(1);
        if self.renorm_counter == 0 {
            let inv_len = 1.0 / (self.cos * self.cos + self.sin * self.sin).sqrt().max(1e-6);
            self.cos *= inv_len;
            self.sin *= inv_len;
        }
        (self.sin, self.cos)
    }
}

pub struct FxChain {
    sample_rate: f32,
    rng: Rng,

    // Sidechain duck from kick
    duck_env: f32,
    duck_release: f32,

    // Melody tempo-synced stereo ping-pong delay
    delay_l: Box<[f32]>,
    delay_r: Box<[f32]>,
    delay_write: usize,
    delay_samples_l: usize,
    delay_samples_r: usize,
    delay_lp_l: f32,
    delay_lp_r: f32,
    delay_wet: f32,

    // Small stereo reverb
    reverb: SmallStereoReverb,

    // Tape wow & flutter
    wow_buf_l: Box<[f32]>,
    wow_buf_r: Box<[f32]>,
    wow_write: usize,
    wow_osc: QuadOsc,
    flutter_osc: QuadOsc,
    wow_depth_samples: f32,
    flutter_depth_samples: f32,

    // Warm low-pass filter
    warm_lp: BiquadLp,

    // Vinyl crackle & rain ambience
    crackle_enabled: bool,
    crackle_gain: f32,
    crackle_lp: BiquadLp,
    crackle_hp_state: f32,
    crackle_pop_env: f32,
    crackle_pop_sign: f32,

    rain_enabled: bool,
    rain_gain: f32,
    rain_pink_l: [f32; 3],
    rain_pink_r: [f32; 3],
    rain_hp_l: f32,
    rain_hp_r: f32,
    rain_swell: QuadOsc,
    rain_drop_env: f32,
    rain_drop_pan: f32,

    // Smooth toggle ramp rate (~250ms)
    ambience_ramp_step: f32,

    // DC blocker
    dc_x1_l: f32,
    dc_y1_l: f32,
    dc_x1_r: f32,
    dc_y1_r: f32,

    // Soft limiter
    lim_env: f32,
    lim_release: f32,
}

impl FxChain {
    pub fn new(sample_rate: u32, seed: u64) -> Self {
        let sr = sample_rate.max(8000) as f32;
        Self {
            sample_rate: sr,
            rng: Rng::new(seed ^ 0xF00D_CAFE_BEEF_1234),
            duck_env: 0.0,
            duck_release: (-4.605_17 / (0.21 * sr)).exp(),
            delay_l: vec![0.0f32; MELODY_DELAY_SIZE].into_boxed_slice(),
            delay_r: vec![0.0f32; MELODY_DELAY_SIZE].into_boxed_slice(),
            delay_write: 0,
            delay_samples_l: ((0.375 * sr) as usize).min(MELODY_DELAY_SIZE - 2),
            delay_samples_r: ((0.500 * sr) as usize).min(MELODY_DELAY_SIZE - 2),
            delay_lp_l: 0.0,
            delay_lp_r: 0.0,
            delay_wet: 0.22,
            reverb: SmallStereoReverb::new(sample_rate),
            wow_buf_l: vec![0.0f32; WOW_DELAY_SIZE].into_boxed_slice(),
            wow_buf_r: vec![0.0f32; WOW_DELAY_SIZE].into_boxed_slice(),
            wow_write: 0,
            wow_osc: QuadOsc::new(0.45, sr, 0.0),
            flutter_osc: QuadOsc::new(6.2, sr, 0.7),
            wow_depth_samples: 0.001 * sr,
            flutter_depth_samples: 0.00012 * sr,
            warm_lp: BiquadLp::new(6200.0, 0.707, sr),
            crackle_enabled: true,
            crackle_gain: 1.0,
            crackle_lp: BiquadLp::new(5600.0, 0.707, sr),
            crackle_hp_state: 0.0,
            crackle_pop_env: 0.0,
            crackle_pop_sign: 1.0,
            rain_enabled: false,
            rain_gain: 0.0,
            rain_pink_l: [0.0; 3],
            rain_pink_r: [0.0; 3],
            rain_hp_l: 0.0,
            rain_hp_r: 0.0,
            rain_swell: QuadOsc::new(0.08, sr, 0.0),
            rain_drop_env: 0.0,
            rain_drop_pan: 0.5,
            ambience_ramp_step: 1.0 / (0.25 * sr).max(1.0),
            dc_x1_l: 0.0,
            dc_y1_l: 0.0,
            dc_x1_r: 0.0,
            dc_y1_r: 0.0,
            lim_env: 0.0,
            lim_release: (-4.605_17 / (0.09 * sr)).exp(),
        }
    }

    pub fn apply_tune(&mut self, cfg: &TuneConfig) {
        let sr = self.sample_rate;
        let beat_secs = 60.0 / cfg.bpm.max(40.0);
        let d_l = if cfg.delay_dotted_eighth {
            beat_secs * 0.75
        } else {
            beat_secs * 0.50
        };
        let d_r = beat_secs * 0.50;
        self.delay_samples_l = ((d_l * sr).round() as usize).clamp(64, MELODY_DELAY_SIZE - 2);
        self.delay_samples_r = ((d_r * sr).round() as usize).clamp(64, MELODY_DELAY_SIZE - 2);
        self.delay_wet = cfg.delay_wet;
        self.reverb.wet = cfg.reverb_wet;
        self.wow_depth_samples = (cfg.wow_depth_ms * 0.001 * sr).clamp(1.0, 120.0);
        self.warm_lp.set_cutoff(cfg.filter_cutoff_hz, 0.707, sr);
    }

    pub fn clear_tails(&mut self) {
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.delay_lp_l = 0.0;
        self.delay_lp_r = 0.0;
        self.reverb.clear();
        self.duck_env = 0.0;
    }

    pub fn set_crackle(&mut self, enabled: bool) {
        self.crackle_enabled = enabled;
    }

    pub fn set_rain(&mut self, enabled: bool) {
        self.rain_enabled = enabled;
    }

    #[inline]
    pub fn process(&mut self, syn: SynthOutput, kick_trig: f32, music_fade: f32) -> (f32, f32) {
        // 1. Sidechain duck envelope
        if kick_trig > self.duck_env {
            self.duck_env = kick_trig.min(1.0);
        }
        let duck_gain = 1.0 - 0.22 * self.duck_env;
        self.duck_env = flush_denormal(self.duck_env * self.duck_release);

        // 2. Melody tempo-synced stereo ping-pong delay
        let r_idx_l = self.delay_write.wrapping_sub(self.delay_samples_l) & MELODY_DELAY_MASK;
        let r_idx_r = self.delay_write.wrapping_sub(self.delay_samples_r) & MELODY_DELAY_MASK;
        let tap_l = self.delay_l[r_idx_l];
        let tap_r = self.delay_r[r_idx_r];

        // Warm low-pass in feedback loop (~2.4 kHz)
        self.delay_lp_l = flush_denormal(self.delay_lp_l + 0.28 * (tap_l - self.delay_lp_l));
        self.delay_lp_r = flush_denormal(self.delay_lp_r + 0.28 * (tap_r - self.delay_lp_r));

        self.delay_l[self.delay_write] = flush_denormal(syn.melody_l + self.delay_lp_r * 0.30);
        self.delay_r[self.delay_write] = flush_denormal(syn.melody_r + self.delay_lp_l * 0.30);
        self.delay_write = (self.delay_write + 1) & MELODY_DELAY_MASK;

        let mel_l = syn.melody_l + tap_l * self.delay_wet;
        let mel_r = syn.melody_r + tap_r * self.delay_wet;

        // 3. Combine ducked harmonic bus + drums
        let bus_l = (syn.music_l + mel_l) * duck_gain + syn.drums_l;
        let bus_r = (syn.music_r + mel_r) * duck_gain + syn.drums_r;

        // 4. Small stereo reverb
        let (rev_l, rev_r) = self.reverb.process(bus_l, bus_r);

        // 5. Tape wow & flutter (modulated stereo delay)
        self.wow_buf_l[self.wow_write] = flush_denormal(rev_l);
        self.wow_buf_r[self.wow_write] = flush_denormal(rev_r);

        let (wow_s, wow_c) = self.wow_osc.next();
        let (flt_s, flt_c) = self.flutter_osc.next();
        let base_delay = self.wow_depth_samples + self.flutter_depth_samples + 4.0;
        let mod_l =
            base_delay + wow_s * self.wow_depth_samples + flt_s * self.flutter_depth_samples;
        let mod_r =
            base_delay + wow_c * self.wow_depth_samples + flt_c * self.flutter_depth_samples;

        let tape_l = read_delay_linear(&self.wow_buf_l, self.wow_write, mod_l);
        let tape_r = read_delay_linear(&self.wow_buf_r, self.wow_write, mod_r);
        self.wow_write = (self.wow_write + 1) & WOW_DELAY_MASK;

        // 6. Warm low-pass filter
        let (lp_l, lp_r) = self.warm_lp.process(tape_l, tape_r);

        // 7. Soft tape saturation, then apply music-only tune transition fade.
        let mut out_l = soft_sat(lp_l * 1.4) * 1.18 * music_fade;
        let mut out_r = soft_sat(lp_r * 1.4) * 1.18 * music_fade;

        // 8. Optional vinyl crackle & rain ambience (continues unchanged across tune fades)
        let (amb_l, amb_r) = self.render_ambience();
        out_l += amb_l;
        out_r += amb_r;

        // 9. DC blocker (~10 Hz 1-pole HPF)
        let dc_l = flush_denormal(out_l - self.dc_x1_l + 0.998 * self.dc_y1_l);
        self.dc_x1_l = out_l;
        self.dc_y1_l = dc_l;

        let dc_r = flush_denormal(out_r - self.dc_x1_r + 0.998 * self.dc_y1_r);
        self.dc_x1_r = out_r;
        self.dc_y1_r = dc_r;

        // 10. Soft limiter (last in chain, strictly <= 0.95, finite)
        let peak = dc_l.abs().max(dc_r.abs());
        if peak > self.lim_env {
            self.lim_env = peak;
        } else {
            self.lim_env = flush_denormal(self.lim_env * self.lim_release);
        }
        let lim_gain = if self.lim_env > 0.62 {
            let over = self.lim_env - 0.62;
            (0.62 + 0.14 * (over / (over + 0.14))) / self.lim_env
        } else {
            1.0
        };

        let final_l = clamp_finite(dc_l * lim_gain);
        let final_r = clamp_finite(dc_r * lim_gain);
        (final_l, final_r)
    }

    #[inline]
    fn render_ambience(&mut self) -> (f32, f32) {
        let mut l = 0.0f32;
        let mut r = 0.0f32;

        // Smoothly ramp crackle gain
        let c_target = if self.crackle_enabled { 1.0 } else { 0.0 };
        if self.crackle_gain < c_target {
            self.crackle_gain = (self.crackle_gain + self.ambience_ramp_step).min(1.0);
        } else if self.crackle_gain > c_target {
            self.crackle_gain = (self.crackle_gain - self.ambience_ramp_step).max(0.0);
        }

        if self.crackle_gain > 0.0001 {
            let w = self.rng.f32_signed();
            // Gentle HPF (~800 Hz) so vinyl noise adds zero low-end mud
            self.crackle_hp_state =
                flush_denormal(self.crackle_hp_state + 0.15 * (w - self.crackle_hp_state));
            let hiss = (w - self.crackle_hp_state) * 0.0014;

            // Occasional subtle vinyl crackle pops (~3.5 per second)
            if self.rng.f32() < (3.5 / self.sample_rate) {
                self.crackle_pop_env = self.rng.range_f32(0.008, 0.020);
                self.crackle_pop_sign = if self.rng.chance(0.5) { 1.0 } else { -1.0 };
            }
            let pop = self.crackle_pop_env * self.crackle_pop_sign;
            self.crackle_pop_env = flush_denormal(self.crackle_pop_env * 0.62);

            // Low-pass vinyl noise & pops around 5.6 kHz so 8-16 kHz stays quiet and warm
            let raw_l = hiss + pop * 0.85;
            let raw_r = hiss * 0.92 + pop * 0.65;
            let (flt_l, flt_r) = self.crackle_lp.process(raw_l, raw_r);

            l += flt_l * self.crackle_gain;
            r += flt_r * self.crackle_gain;
        }

        // Smoothly ramp rain gain
        let r_target = if self.rain_enabled { 1.0 } else { 0.0 };
        if self.rain_gain < r_target {
            self.rain_gain = (self.rain_gain + self.ambience_ramp_step).min(1.0);
        } else if self.rain_gain > r_target {
            self.rain_gain = (self.rain_gain - self.ambience_ramp_step).max(0.0);
        }

        if self.rain_gain > 0.0001 {
            let wl = self.rng.f32_signed();
            let wr = self.rng.f32_signed();
            // 3-stage pink-ish filter
            self.rain_pink_l[0] = flush_denormal(0.996 * self.rain_pink_l[0] + wl * 0.099);
            self.rain_pink_l[1] = flush_denormal(0.975 * self.rain_pink_l[1] + wl * 0.24);
            self.rain_pink_l[2] = flush_denormal(0.88 * self.rain_pink_l[2] + wl * 0.35);
            let pl = (self.rain_pink_l[0] + self.rain_pink_l[1] + self.rain_pink_l[2]) * 0.25;

            self.rain_pink_r[0] = flush_denormal(0.996 * self.rain_pink_r[0] + wr * 0.099);
            self.rain_pink_r[1] = flush_denormal(0.975 * self.rain_pink_r[1] + wr * 0.24);
            self.rain_pink_r[2] = flush_denormal(0.88 * self.rain_pink_r[2] + wr * 0.35);
            let pr = (self.rain_pink_r[0] + self.rain_pink_r[1] + self.rain_pink_r[2]) * 0.25;

            // Gentle high-pass to remove muddy sub-rumble
            self.rain_hp_l = flush_denormal(self.rain_hp_l + 0.06 * (pl - self.rain_hp_l));
            self.rain_hp_r = flush_denormal(self.rain_hp_r + 0.06 * (pr - self.rain_hp_r));
            let bed_l = pl - self.rain_hp_l;
            let bed_r = pr - self.rain_hp_r;

            let (swell, _) = self.rain_swell.next();
            let swell_mod = 0.88 + 0.12 * swell;

            // Occasional soft raindrop patters
            if self.rng.f32() < (7.0 / self.sample_rate) {
                self.rain_drop_env = self.rng.range_f32(0.008, 0.020);
                self.rain_drop_pan = self.rng.f32();
            }
            let drop = self.rain_drop_env * self.rng.f32_signed();
            self.rain_drop_env = flush_denormal(self.rain_drop_env * 0.94);

            let g = self.rain_gain * 0.055 * swell_mod;
            l += bed_l * g + drop * self.rain_drop_pan * self.rain_gain;
            r += bed_r * g + drop * (1.0 - self.rain_drop_pan) * self.rain_gain;
        }

        (l, r)
    }
}

#[inline]
fn read_delay_linear(buf: &[f32], write_idx: usize, delay_samples: f32) -> f32 {
    let d_int = delay_samples as usize;
    let frac = delay_samples - (d_int as f32);
    let idx0 = write_idx.wrapping_sub(d_int) & WOW_DELAY_MASK;
    let idx1 = idx0.wrapping_sub(1) & WOW_DELAY_MASK;
    let a = buf[idx0];
    let b = buf[idx1];
    a + (b - a) * frac
}

#[inline]
fn soft_sat(x: f32) -> f32 {
    let x2 = x * x;
    if x.abs() > 3.0 {
        x.signum()
    } else {
        x * (27.0 + x2) / (27.0 + 9.0 * x2)
    }
}

#[inline]
fn clamp_finite(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-0.95, 0.95)
    } else {
        0.0
    }
}
