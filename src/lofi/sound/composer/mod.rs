pub mod patterns;

use super::rng::Rng;
use super::theory::{
    self, ChordQuality, ChordSpec, Mood, PROGRESSIONS, bass_root_midi, is_consonant_over_chord,
    nearest_chord_tone, nearest_scale_tone, passing_chord_into, substitute_extension, voice_chord,
    voice_chord_with_bias,
};

#[allow(unused_imports)]
pub use patterns::{
    A2Development, ALL_BASS_INSTRUMENTS, ALL_CHORD_INSTRUMENTS, ALL_COMPING_STYLES, ALL_DRUM_KITS,
    ALL_LEAD_INSTRUMENTS, BassInstrument, ChordInstrument, CompingStyle, DrumGroove, DrumKitKind,
    GROOVES, HAT_PATTERNS, HatPattern, LeadInstrument, MAX_SECTIONS, MOTIF_TEMPLATES, PercKind,
    STRUCTURES, SectionKind, SectionSpec, SongStructure, TuneHistory,
};

pub const MELODY_MIN_MIDI: u8 = 67;
pub const MELODY_MAX_MIDI: u8 = 86;
pub const BASS_MIN_MIDI: u8 = 31;
pub const BASS_MAX_MIDI: u8 = 50;

pub const MAX_BAR_EVENTS: usize = 192;

#[derive(Copy, Clone, Debug)]
pub struct DrumKitParams {
    pub kind: DrumKitKind,
    pub kick_base_hz: f32,
    pub kick_decay: f32,
    pub snare_rim_blend: f32, // 0.0 = dusty snare, 1.0 = woody rimshot
    pub snare_tone_hz: f32,
    pub hat_brightness: f32,
    pub drum_level: f32,
    pub enabled: bool,
}

#[derive(Copy, Clone, Debug)]
pub struct MotifNote {
    /// Step in a 2-bar (32-sixteenth) phrase.
    pub step: u8,
    /// Relative semitone offset from motif anchor (used for contour).
    pub contour: i8,
    /// Duration in 16th-note steps (1..=8).
    pub dur_steps: u8,
    pub velocity: f32,
}

#[derive(Copy, Clone, Debug)]
pub struct TuneConfig {
    pub seed: u64,
    pub mood: Mood,
    pub key_pc: u8,
    pub is_minor: bool,
    pub progression_idx: usize,
    pub progression_b_idx: usize,
    pub breakdown_uses_b: bool,
    pub bpm: f32,
    pub swing: f32,
    pub triplet_feel: bool,
    pub keys_led: bool,
    pub chord_instrument: ChordInstrument,
    pub lead_instrument: LeadInstrument,
    pub bass_instrument: BassInstrument,
    pub keys_brightness: f32,
    pub keys_tremolo_rate: f32,
    pub keys_tremolo_depth: f32,
    pub filter_cutoff_hz: f32,
    pub wow_depth_ms: f32,
    pub reverb_wet: f32,
    pub delay_wet: f32,
    pub delay_dotted_eighth: bool,
    pub drum_kit: DrumKitParams,
    pub groove_idx: usize,
    pub hat_pattern_idx: usize,
    pub hat_pattern_a2_idx: usize,
    pub structure_idx: usize,
    pub sections: [SectionSpec; MAX_SECTIONS],
    pub num_sections: usize,
    pub total_bars: u16,
    pub motif_a_template: usize,
    pub motif_a: [MotifNote; 8],
    pub motif_a_len: usize,
    pub motif_a_anchor: u8,
    pub motif_b_template: usize,
    pub motif_b: [MotifNote; 8],
    pub motif_b_len: usize,
    pub motif_b_anchor: u8,
    pub a2_development: A2Development,
    pub melody_density: f32,
    pub comping_a: CompingStyle,
    pub comping_b: CompingStyle,
    pub comping_a2: CompingStyle,
}

impl TuneConfig {
    /// Approximate duration of the tune in seconds (excluding decaying tail).
    pub fn duration_secs(&self) -> f32 {
        (self.total_bars as f32) * 240.0 / self.bpm
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    KeysNote,
    MelodyNote,
    BassNote,
    PadNote,
    Kick,
    Snare,
    RimShot,
    ClosedHat,
    OpenHat,
    Shaker,
    Ride,
}

#[derive(Copy, Clone, Debug)]
pub struct NoteEvent {
    pub sample_offset: u32,
    pub kind: EventKind,
    pub midi_note: u8,
    pub velocity: f32,
    pub duration_samples: u32,
    /// 16th-note step index (0..16) for rhythmic/test inspection.
    pub step: u8,
}

impl NoteEvent {
    const EMPTY: Self = Self {
        sample_offset: 0,
        kind: EventKind::Kick,
        midi_note: 0,
        velocity: 0.0,
        duration_samples: 0,
        step: 0,
    };
}

pub struct BarEvents {
    pub events: [NoteEvent; MAX_BAR_EVENTS],
    pub len: usize,
    pub dropped_events: usize,
    pub bar_samples: u32,
    pub chord_root_pc: u8,
    pub chord_spec: ChordSpec,
    pub voicing: [u8; 4],
    /// Optional second chord for split bars (beats 3-4, steps 8..16).
    pub chord_second: Option<(u8, ChordQuality)>,
    pub voicing_second: Option<[u8; 4]>,
    pub section: SectionKind,
}

impl BarEvents {
    pub fn empty() -> Self {
        Self {
            events: [NoteEvent::EMPTY; MAX_BAR_EVENTS],
            len: 0,
            dropped_events: 0,
            bar_samples: 0,
            chord_root_pc: 0,
            chord_spec: PROGRESSIONS[0].chords[0],
            voicing: [55, 60, 64, 67],
            chord_second: None,
            voicing_second: None,
            section: SectionKind::Intro,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.chord_second = None;
        self.voicing_second = None;
    }

    #[inline]
    pub fn push(&mut self, ev: NoteEvent) {
        if self.len < MAX_BAR_EVENTS {
            self.events[self.len] = ev;
            self.len += 1;
        } else {
            self.dropped_events = self.dropped_events.saturating_add(1);
        }
    }

    /// Returns the active `(root_pc, quality)` sounding at 16th-note `step` (0..16).
    #[inline]
    pub fn chord_at_step(&self, step: u8) -> (u8, ChordQuality) {
        if step >= 8
            && let Some(c2) = self.chord_second
        {
            return c2;
        }
        (self.chord_root_pc, self.chord_spec.quality)
    }

    pub fn sort_by_offset(&mut self) {
        // Insertion sort (N <= 192, zero allocations).
        for i in 1..self.len {
            let key = self.events[i];
            let mut j = i;
            while j > 0 && self.events[j - 1].sample_offset > key.sample_offset {
                self.events[j] = self.events[j - 1];
                j -= 1;
            }
            self.events[j] = key;
        }
    }
}

pub struct Composer {
    pub config: TuneConfig,
    rng: Rng,
    prev_voicing: Option<[u8; 4]>,
    prev_melody_midi: i32,
    prev_melody_leap: i32,
    current_bar: u16,
    bars_since_melody_rest: u8,
}

impl Composer {
    pub fn new(
        tune_seed: u64,
        mood: Mood,
        prev_key_pc: Option<u8>,
        prev_prog_idx: Option<usize>,
    ) -> Self {
        let mut history = TuneHistory::new();
        if let Some(p) = prev_prog_idx {
            history.record(
                p,
                p,
                prev_key_pc.unwrap_or(255),
                ChordInstrument::EPiano,
                LeadInstrument::EPiano,
                usize::MAX,
                usize::MAX,
                0.0,
            );
            history.last_chord_inst = None;
            history.last_lead_inst = None;
            history.last_groove = None;
            history.last_structure = None;
            history.last_bpm = None;
            history.last_key = prev_key_pc;
        } else {
            history.last_key = prev_key_pc;
        }
        Self::new_with_history(tune_seed, mood, &mut history)
    }

    pub fn new_with_history(tune_seed: u64, mood: Mood, history: &mut TuneHistory) -> Self {
        let mut rng = Rng::new(tune_seed);
        let config = generate_tune_config(tune_seed, mood, history, &mut rng);
        history.record(
            config.progression_idx,
            config.progression_b_idx,
            config.key_pc,
            config.chord_instrument,
            config.lead_instrument,
            config.groove_idx,
            config.structure_idx,
            config.bpm,
        );
        let anchor = config.motif_a_anchor as i32;
        Self {
            config,
            rng,
            prev_voicing: None,
            prev_melody_midi: anchor,
            prev_melody_leap: 0,
            current_bar: 0,
            bars_since_melody_rest: 0,
        }
    }

    pub fn current_bar(&self) -> u16 {
        self.current_bar
    }

    pub fn is_finished(&self) -> bool {
        self.current_bar >= self.config.total_bars
    }

    pub fn bar_samples(&self, sample_rate: u32) -> u32 {
        let beats_per_bar = 4.0_f64;
        let secs = beats_per_bar * 60.0 / (self.config.bpm as f64);
        (secs * sample_rate as f64).round() as u32
    }

    /// Generates the next bar's events into `out` and advances `current_bar`.
    pub fn generate_next_bar(&mut self, sample_rate: u32, out: &mut BarEvents) {
        out.clear();
        let bar_idx = self.current_bar;
        self.current_bar = self.current_bar.saturating_add(1);

        let bar_samples = self.bar_samples(sample_rate);
        out.bar_samples = bar_samples;

        let (section, bar_in_section, section_bars, key_shift) = self.section_at(bar_idx);
        out.section = section;
        let effective_key_pc = (self.config.key_pc + key_shift) % 12;

        let is_final_bar = bar_idx + 1 == self.config.total_bars;

        if is_final_bar {
            // Final bar resolves to the tonic (Maj9 or Min9), voice-led, one held strummed
            // chord with a soft root in the bass.
            let tonic_quality = if self.config.is_minor {
                ChordQuality::Min9
            } else {
                ChordQuality::Maj9
            };
            let chord_spec = ChordSpec {
                root_offset: 0,
                quality: tonic_quality,
            };
            let chord_root_pc = effective_key_pc;
            let voicing = voice_chord(
                chord_root_pc,
                chord_spec.quality,
                self.prev_voicing.as_ref(),
            );
            self.prev_voicing = Some(voicing);

            out.chord_root_pc = chord_root_pc;
            out.chord_spec = chord_spec;
            out.voicing = voicing;

            let strum_step = (self.rng.range_f32(0.012, 0.022) * sample_rate as f32) as u32;
            let dur_held = (bar_samples as f32 * 0.96) as u32;
            for (i, &midi) in voicing.iter().enumerate() {
                let offset = (i as u32 * strum_step).min(bar_samples.saturating_sub(1));
                let vel = (0.42 * self.rng.range_f32(0.90, 1.06)).clamp(0.20, 0.55);
                out.push(NoteEvent {
                    sample_offset: offset,
                    kind: EventKind::KeysNote,
                    midi_note: midi,
                    velocity: vel,
                    duration_samples: dur_held,
                    step: 0,
                });
            }

            let root_bass = bass_root_midi(chord_root_pc);
            out.push(NoteEvent {
                sample_offset: 0,
                kind: EventKind::BassNote,
                midi_note: root_bass,
                velocity: 0.36,
                duration_samples: (bar_samples as f32 * 0.90) as u32,
                step: 0,
            });

            out.sort_by_offset();
            return;
        }

        // Choose progression for this section (restarts at chord 0 at each section boundary).
        let prog_idx = match section {
            SectionKind::B | SectionKind::B2 => self.config.progression_b_idx,
            SectionKind::Breakdown => {
                if self.config.breakdown_uses_b {
                    self.config.progression_b_idx
                } else {
                    self.config.progression_idx
                }
            }
            _ => self.config.progression_idx,
        };
        let prog = &PROGRESSIONS[prog_idx];
        let prog_len = prog.chords.len();
        let chord_idx = (bar_in_section as usize) % prog_len;
        let next_chord_idx = (bar_in_section as usize + 1) % prog_len;
        let mut chord_spec = prog.chords[chord_idx];
        let next_chord_spec = prog.chords[next_chord_idx];

        let is_repeat_pass = (bar_in_section as usize) >= prog_len
            || matches!(section, SectionKind::A2 | SectionKind::B2);
        let is_phrase_end = (bar_in_section + 1).is_multiple_of(4);
        let is_section_end = bar_in_section + 1 == section_bars;

        // Subtle harmonic variations on repeat passes (extension sub, register shift, or split bar).
        let mut register_bias = 0i32;
        if is_repeat_pass && !matches!(section, SectionKind::Intro | SectionKind::Outro) {
            if self.rng.chance(0.25) {
                chord_spec.quality = substitute_extension(chord_spec.quality);
            }
            if self.rng.chance(0.28) {
                register_bias = if self.rng.chance(0.5) { 3 } else { -3 };
            }
        }

        let chord_root_pc = (effective_key_pc + chord_spec.root_offset) % 12;
        let next_root_pc = (effective_key_pc + next_chord_spec.root_offset) % 12;

        let voicing = voice_chord_with_bias(
            chord_root_pc,
            chord_spec.quality,
            self.prev_voicing.as_ref(),
            register_bias,
        );
        self.prev_voicing = Some(voicing);

        out.chord_root_pc = chord_root_pc;
        out.chord_spec = chord_spec;
        out.voicing = voicing;

        // Optional split bar on repeat passes or phrase ends: passing/approach chord in beats 3-4.
        let allow_split = !matches!(
            section,
            SectionKind::Intro | SectionKind::DrumIntro | SectionKind::Outro
        ) && next_root_pc != chord_root_pc
            && (is_phrase_end || is_repeat_pass);
        if allow_split && self.rng.chance(if is_phrase_end { 0.34 } else { 0.16 }) {
            let variant = self.rng.range_usize(0, 3);
            let (pass_root, pass_qual) = passing_chord_into(next_root_pc, variant);
            if pass_root != chord_root_pc {
                let v2 = voice_chord(pass_root, pass_qual, Some(&voicing));
                self.prev_voicing = Some(v2);
                out.chord_second = Some((pass_root, pass_qual));
                out.voicing_second = Some(v2);
            }
        }

        // Layer enablement per section.
        let play_keys = section != SectionKind::DrumIntro;
        let play_pad = matches!(
            section,
            SectionKind::B
                | SectionKind::B2
                | SectionKind::Breakdown
                | SectionKind::A2
                | SectionKind::Outro
        ) || (section == SectionKind::Intro && bar_in_section >= section_bars / 2);
        let play_bass = matches!(
            section,
            SectionKind::A | SectionKind::B | SectionKind::A2 | SectionKind::B2
        ) || (section == SectionKind::Breakdown
            && self.config.mood != Mood::Sleepy)
            || (section == SectionKind::DrumIntro && bar_in_section >= 2);
        let play_drums = self.config.drum_kit.enabled
            && matches!(
                section,
                SectionKind::DrumIntro
                    | SectionKind::A
                    | SectionKind::B
                    | SectionKind::A2
                    | SectionKind::B2
            );
        let play_intro_hat = self.config.drum_kit.enabled
            && section == SectionKind::Intro
            && bar_in_section + 2 >= section_bars;
        let play_melody = !self.config.keys_led
            && match section {
                SectionKind::Intro | SectionKind::DrumIntro | SectionKind::Outro => false,
                SectionKind::A | SectionKind::B | SectionKind::A2 | SectionKind::B2 => true,
                SectionKind::Breakdown => bar_in_section >= 2,
            };

        let section_energy = match section {
            SectionKind::Intro => 0.78,
            SectionKind::DrumIntro => 0.84,
            SectionKind::A => 0.92,
            SectionKind::B => 1.0,
            SectionKind::Breakdown => 0.80,
            SectionKind::A2 => 0.98,
            SectionKind::B2 => 1.0,
            SectionKind::Outro => {
                let progress = (bar_in_section as f32) / (section_bars.max(1) as f32);
                0.76 * (1.0 - 0.40 * progress)
            }
        };

        // 1. Keys / chord instrument
        if play_keys {
            let style = match section {
                SectionKind::Intro | SectionKind::Outro => CompingStyle::Held,
                SectionKind::Breakdown => {
                    if self.config.comping_a == CompingStyle::Arpeggiated {
                        CompingStyle::Arpeggiated
                    } else {
                        CompingStyle::Rolled
                    }
                }
                SectionKind::B | SectionKind::B2 => self.config.comping_b,
                SectionKind::A2 => self.config.comping_a2,
                _ => self.config.comping_a,
            };
            let voicing_second = out.voicing_second;
            self.schedule_keys(
                out,
                &voicing,
                voicing_second.as_ref(),
                bar_samples,
                sample_rate,
                style,
                section_energy,
            );
        }

        // 2. Warm pad (sustained top/middle chord voices, quiet)
        if play_pad {
            let pad_vel = 0.24 * section_energy;
            if let Some(v2) = out.voicing_second {
                let half_dur = (bar_samples as f32 * 0.48) as u32;
                let half_off = bar_samples / 2;
                for &note in &[voicing[0], voicing[2]] {
                    out.push(NoteEvent {
                        sample_offset: 0,
                        kind: EventKind::PadNote,
                        midi_note: note,
                        velocity: pad_vel,
                        duration_samples: half_dur,
                        step: 0,
                    });
                }
                for &note in &[v2[0], v2[2]] {
                    out.push(NoteEvent {
                        sample_offset: half_off,
                        kind: EventKind::PadNote,
                        midi_note: note,
                        velocity: pad_vel,
                        duration_samples: half_dur,
                        step: 8,
                    });
                }
            } else {
                let pad_dur = (bar_samples as f32 * 0.98) as u32;
                for &note in &[voicing[0], voicing[2]] {
                    out.push(NoteEvent {
                        sample_offset: 0,
                        kind: EventKind::PadNote,
                        midi_note: note,
                        velocity: pad_vel,
                        duration_samples: pad_dur,
                        step: 0,
                    });
                }
            }
        }

        // 3. Drums (develop across sections, with dropout/kickless bars and fills)
        let mut kick_steps = [false; 16];
        if play_drums {
            self.schedule_drums(
                out,
                section,
                bar_in_section,
                bar_samples,
                sample_rate,
                section_energy,
                is_phrase_end,
                is_section_end,
                &mut kick_steps,
            );
        } else if play_intro_hat {
            let hat_scale = 0.45 * self.config.drum_kit.drum_level;
            let hp = &HAT_PATTERNS[self.config.hat_pattern_idx];
            for step in (0..16).step_by(2) {
                if hp.main[step] > 0.0 {
                    let offset = self.step_to_sample(step, bar_samples, sample_rate, 3.0);
                    out.push(NoteEvent {
                        sample_offset: offset,
                        kind: perc_to_event(hp.perc),
                        midi_note: 42,
                        velocity: (hp.main[step] * hat_scale).clamp(0.05, 0.7),
                        duration_samples: sample_rate / 20,
                        step: step as u8,
                    });
                }
            }
        }

        // 4. Bass (follows actual chord per beat, including split bars!)
        if play_bass {
            self.schedule_bass(
                out,
                chord_root_pc,
                out.chord_second.map(|(r, _)| r),
                next_root_pc,
                bar_samples,
                sample_rate,
                section_energy,
                &kick_steps,
                play_drums,
            );
        }

        // 5. Sparse motif-based melody (follows actual chord per beat, including split bars!)
        if play_melody {
            self.schedule_melody(
                out,
                section,
                bar_in_section,
                effective_key_pc,
                bar_samples,
                sample_rate,
                section_energy,
            );
        } else {
            self.bars_since_melody_rest = 0;
        }

        out.sort_by_offset();
    }

    fn section_at(&self, bar_idx: u16) -> (SectionKind, u16, u16, u8) {
        let mut acc = 0u16;
        for sec in &self.config.sections[..self.config.num_sections] {
            if bar_idx < acc + sec.bars {
                return (sec.kind, bar_idx - acc, sec.bars, sec.key_shift);
            }
            acc += sec.bars;
        }
        let last = self.config.sections[self.config.num_sections - 1];
        (
            last.kind,
            last.bars.saturating_sub(1),
            last.bars,
            last.key_shift,
        )
    }

    /// Converts a 16th-note step (0..16) to a sample offset within the bar,
    /// applying 16th-note swing (or 12/8 triplet shuffle) and humanisation jitter.
    fn step_to_sample(
        &mut self,
        step: usize,
        bar_samples: u32,
        sample_rate: u32,
        jitter_ms: f32,
    ) -> u32 {
        let base = if self.config.triplet_feel {
            // 12/8 triplet-swung feel: each beat is divided into 3 triplet eighths;
            // map 16th steps within each beat (0, 1, 2, 3) onto (0.0, 0.333, 0.667, 0.833).
            let beat = step / 4;
            let sub = step % 4;
            let beat_samples = bar_samples as f32 / 4.0;
            let sub_frac = match sub {
                0 => 0.0,
                1 => 1.0 / 3.0,
                2 => 2.0 / 3.0,
                _ => 5.0 / 6.0,
            };
            (beat as f32 + sub_frac) * beat_samples
        } else {
            let eighth_idx = step / 2;
            let is_odd = (step % 2) == 1;
            let eighth_samples = bar_samples as f32 / 8.0;
            if is_odd {
                (eighth_idx as f32 + self.config.swing) * eighth_samples
            } else {
                (eighth_idx as f32) * eighth_samples
            }
        };
        let jitter = self.rng.f32_signed() * jitter_ms * 0.001 * sample_rate as f32;
        (base + jitter).clamp(0.0, (bar_samples.saturating_sub(1)) as f32) as u32
    }

    #[allow(clippy::too_many_arguments)]
    fn schedule_keys(
        &mut self,
        out: &mut BarEvents,
        voicing1: &[u8; 4],
        voicing2: Option<&[u8; 4]>,
        bar_samples: u32,
        sample_rate: u32,
        style: CompingStyle,
        energy: f32,
    ) {
        let base_vel = if self.config.keys_led {
            0.58 * energy
        } else {
            0.52 * energy
        };
        let strum_ms = match style {
            CompingStyle::Rolled => self.rng.range_f32(0.022, 0.036),
            _ => self.rng.range_f32(0.008, 0.016),
        };
        let strum_step = (strum_ms * sample_rate as f32) as u32;

        // If split bar, play voicing1 on beats 1-2 and voicing2 on beats 3-4.
        if let Some(v2) = voicing2 {
            let half_dur = (bar_samples as f32 * 0.46) as u32;
            let off2 = self.step_to_sample(8, bar_samples, sample_rate, 3.0);
            self.push_chord_strum(
                out,
                voicing1,
                0,
                0,
                strum_step,
                half_dur,
                base_vel,
                bar_samples,
                sample_rate,
            );
            self.push_chord_strum(
                out,
                v2,
                off2,
                8,
                strum_step,
                half_dur,
                base_vel * 0.90,
                bar_samples,
                sample_rate,
            );
            return;
        }

        match style {
            CompingStyle::Held => {
                let dur = (bar_samples as f32 * 0.94) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur,
                    base_vel * 1.04,
                    bar_samples,
                    sample_rate,
                );
            }
            CompingStyle::Charleston => {
                // Beat 1 (step 0) + "and" of 2 (step 6)
                let dur1 = (bar_samples as f32 * 0.34) as u32;
                let off2 = self.step_to_sample(6, bar_samples, sample_rate, 4.0);
                let dur2 = (bar_samples as f32 * 0.52) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur1,
                    base_vel * 0.88,
                    bar_samples,
                    sample_rate,
                );
                self.push_chord_strum(
                    out,
                    voicing1,
                    off2,
                    6,
                    strum_step,
                    dur2,
                    base_vel * 0.68,
                    bar_samples,
                    sample_rate,
                );
            }
            CompingStyle::OffbeatStabs => {
                // Soft anchor on step 0 + syncopated upper stabs on steps 6 and 12
                let dur1 = (bar_samples as f32 * 0.30) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur1,
                    base_vel * 0.82,
                    bar_samples,
                    sample_rate,
                );
                for &st in &[6usize, 12] {
                    let off = self.step_to_sample(st, bar_samples, sample_rate, 4.0);
                    let dur = (bar_samples as f32 * 0.22) as u32;
                    for (i, &midi) in voicing1[1..].iter().enumerate() {
                        let o = (off + i as u32 * strum_step).min(bar_samples - 1);
                        let vel =
                            (base_vel * 0.62 * self.rng.range_f32(0.88, 1.06)).clamp(0.12, 0.72);
                        out.push(NoteEvent {
                            sample_offset: o,
                            kind: EventKind::KeysNote,
                            midi_note: midi,
                            velocity: vel,
                            duration_samples: dur,
                            step: st as u8,
                        });
                    }
                }
            }
            CompingStyle::Arpeggiated => {
                // Broken chord flowing across the bar (steps 0, 2, 4, 6, 8, 10, 12, 14)
                let pattern = [0usize, 1, 2, 3, 2, 1, 3, 2];
                let dur = (bar_samples as f32 * 0.56) as u32;
                for (idx, &vi) in pattern.iter().enumerate() {
                    let st = idx * 2;
                    if idx >= 5 && self.rng.chance(0.20) {
                        continue;
                    }
                    let off = self.step_to_sample(st, bar_samples, sample_rate, 4.5);
                    let accent = if idx == 0 { 1.12 } else { 0.92 };
                    let vel =
                        (base_vel * accent * self.rng.range_f32(0.88, 1.08)).clamp(0.18, 0.85);
                    out.push(NoteEvent {
                        sample_offset: off,
                        kind: EventKind::KeysNote,
                        midi_note: voicing1[vi],
                        velocity: vel,
                        duration_samples: dur,
                        step: st as u8,
                    });
                }
            }
            CompingStyle::HalfBar => {
                let dur = (bar_samples as f32 * 0.44) as u32;
                let off2 = self.step_to_sample(8, bar_samples, sample_rate, 4.0);
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur,
                    base_vel * 0.88,
                    bar_samples,
                    sample_rate,
                );
                self.push_chord_strum(
                    out,
                    voicing1,
                    off2,
                    8,
                    strum_step,
                    dur,
                    base_vel * 0.68,
                    bar_samples,
                    sample_rate,
                );
            }
            CompingStyle::Anticipated => {
                // Held chord + gentle push on step 10 or 14
                let dur1 = (bar_samples as f32 * 0.58) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur1,
                    base_vel * 0.90,
                    bar_samples,
                    sample_rate,
                );
                let st = if self.rng.chance(0.6) { 10 } else { 14 };
                let off2 = self.step_to_sample(st, bar_samples, sample_rate, 4.0);
                let dur2 = (bar_samples as f32 * 0.26) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    off2,
                    st as u8,
                    strum_step,
                    dur2,
                    base_vel * 0.60,
                    bar_samples,
                    sample_rate,
                );
            }
            CompingStyle::Rolled => {
                let dur = (bar_samples as f32 * 0.92) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur,
                    base_vel * 1.02,
                    bar_samples,
                    sample_rate,
                );
                // Soft upper-note echo on beat 3.5 (step 10)
                if self.rng.chance(0.55) {
                    let off = self.step_to_sample(10, bar_samples, sample_rate, 5.0);
                    out.push(NoteEvent {
                        sample_offset: off,
                        kind: EventKind::KeysNote,
                        midi_note: voicing1[3],
                        velocity: (base_vel * 0.54).clamp(0.12, 0.60),
                        duration_samples: (bar_samples as f32 * 0.30) as u32,
                        step: 10,
                    });
                }
            }
            CompingStyle::SyncopatedNeoSoul => {
                // Beat 1 + soft grace comping on steps 7 and 12
                let dur1 = (bar_samples as f32 * 0.40) as u32;
                self.push_chord_strum(
                    out,
                    voicing1,
                    0,
                    0,
                    strum_step,
                    dur1,
                    base_vel * 0.86,
                    bar_samples,
                    sample_rate,
                );
                let off_a = self.step_to_sample(7, bar_samples, sample_rate, 4.0);
                let off_b = self.step_to_sample(12, bar_samples, sample_rate, 4.0);
                for (i, &midi) in voicing1[1..].iter().enumerate() {
                    out.push(NoteEvent {
                        sample_offset: (off_a + i as u32 * strum_step).min(bar_samples - 1),
                        kind: EventKind::KeysNote,
                        midi_note: midi,
                        velocity: (base_vel * 0.46).clamp(0.10, 0.54),
                        duration_samples: (bar_samples as f32 * 0.22) as u32,
                        step: 7,
                    });
                }
                self.push_chord_strum(
                    out,
                    voicing1,
                    off_b,
                    12,
                    strum_step,
                    (bar_samples as f32 * 0.22) as u32,
                    base_vel * 0.58,
                    bar_samples,
                    sample_rate,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_chord_strum(
        &mut self,
        out: &mut BarEvents,
        voicing: &[u8; 4],
        base_offset: u32,
        step: u8,
        strum_step: u32,
        dur: u32,
        base_vel: f32,
        bar_samples: u32,
        sample_rate: u32,
    ) {
        for (i, &midi) in voicing.iter().enumerate() {
            let jitter = (self.rng.f32() * 0.003 * sample_rate as f32) as u32;
            let offset = (base_offset + i as u32 * strum_step + jitter).min(bar_samples - 1);
            let vel = (base_vel * self.rng.range_f32(0.88, 1.08)).clamp(0.14, 0.85);
            out.push(NoteEvent {
                sample_offset: offset,
                kind: EventKind::KeysNote,
                midi_note: midi,
                velocity: vel,
                duration_samples: dur,
                step,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn schedule_drums(
        &mut self,
        out: &mut BarEvents,
        section: SectionKind,
        bar_in_section: u16,
        bar_samples: u32,
        sample_rate: u32,
        energy: f32,
        is_phrase_end: bool,
        is_section_end: bool,
        kick_steps: &mut [bool; 16],
    ) {
        let level = self.config.drum_kit.drum_level * energy;
        let groove = &GROOVES[self.config.groove_idx];

        // Choose section-appropriate hat/percussion pattern so drums develop over the tune.
        let hat_idx = match section {
            SectionKind::A2 | SectionKind::B2 => self.config.hat_pattern_a2_idx,
            SectionKind::A | SectionKind::DrumIntro => {
                // Slightly sparser in A when B will open up.
                if bar_in_section < 4 && self.config.hat_pattern_idx == 2 {
                    0
                } else {
                    self.config.hat_pattern_idx
                }
            }
            _ => self.config.hat_pattern_idx,
        };
        let hp = &HAT_PATTERNS[hat_idx];

        // Section-level snare vs rimshot contrast (rim in A/DrumIntro, fuller snare in B/A2/B2).
        let use_rim_in_section = matches!(section, SectionKind::A | SectionKind::DrumIntro)
            && self.config.drum_kit.kind != DrumKitKind::MellowBrush;

        // Occasional kickless bar (breather) or half-bar dropout before a section change.
        let kickless_bar = !is_section_end
            && bar_in_section > 0
            && matches!(section, SectionKind::B | SectionKind::A2)
            && self.rng.chance(0.12);
        let dropout_tail = is_section_end && self.rng.chance(0.28);

        for step in 0..16 {
            if dropout_tail && (8..14).contains(&step) {
                continue;
            }

            // Kick
            if !kickless_bar {
                let k_prob = groove.kick[step];
                let k_hit = if step == 0 || k_prob >= 0.99 {
                    true
                } else if k_prob > 0.0 {
                    self.rng.chance(k_prob)
                } else {
                    false
                };
                if k_hit {
                    kick_steps[step] = true;
                    let offset = if step == 0 {
                        (self.rng.f32() * 0.002 * sample_rate as f32) as u32
                    } else {
                        self.step_to_sample(step, bar_samples, sample_rate, 3.5)
                    };
                    let accent = if step == 0 { 1.0 } else { 0.82 };
                    let vel = (accent * level * self.rng.range_f32(0.90, 1.05)).clamp(0.10, 1.0);
                    out.push(NoteEvent {
                        sample_offset: offset,
                        kind: EventKind::Kick,
                        midi_note: 36,
                        velocity: vel,
                        duration_samples: sample_rate / 4,
                        step: step as u8,
                    });
                }
            }

            // Snare / Rimshot (sits slightly late: +4 to +9 ms!)
            let s_prob = groove.snare[step];
            let s_hit = if s_prob >= 0.99 {
                true
            } else if s_prob > 0.0 {
                self.rng.chance(s_prob)
            } else {
                false
            };
            if s_hit {
                let base_off = self.step_to_sample(step, bar_samples, sample_rate, 2.0);
                let late_samples = (self.rng.range_f32(0.004, 0.009) * sample_rate as f32) as u32;
                let offset = (base_off + late_samples).min(bar_samples - 1);
                let is_backbeat = step == 4 || step == 8 || step == 12 || step == 6 || step == 14;
                let accent = if is_backbeat && s_prob >= 0.8 {
                    0.95
                } else {
                    0.44
                };
                let vel = (accent * level * self.rng.range_f32(0.88, 1.06)).clamp(0.08, 0.95);
                out.push(NoteEvent {
                    sample_offset: offset,
                    kind: if use_rim_in_section {
                        EventKind::RimShot
                    } else {
                        EventKind::Snare
                    },
                    midi_note: 38,
                    velocity: vel,
                    duration_samples: sample_rate / 5,
                    step: step as u8,
                });
            }

            // Open hat
            let oh_prob = hp.open_hat[step];
            let mut played_open = false;
            if oh_prob > 0.0 && self.config.mood != Mood::Sleepy && self.rng.chance(oh_prob) {
                played_open = true;
                let offset = self.step_to_sample(step, bar_samples, sample_rate, 4.0);
                let vel = (0.48 * level * self.rng.range_f32(0.85, 1.05)).clamp(0.06, 0.70);
                out.push(NoteEvent {
                    sample_offset: offset,
                    kind: EventKind::OpenHat,
                    midi_note: 46,
                    velocity: vel,
                    duration_samples: sample_rate / 4,
                    step: step as u8,
                });
            }

            // Main hat / shaker / ride
            let ch_prob = hp.main[step];
            let mood_scale = if self.config.mood == Mood::Sleepy {
                0.75
            } else {
                1.0
            };
            if !played_open && ch_prob > 0.0 && self.rng.chance(ch_prob * mood_scale) {
                let offset = self.step_to_sample(step, bar_samples, sample_rate, 4.5);
                let groove_accent = match step % 4 {
                    0 => 0.74,
                    2 => 0.56,
                    _ => 0.36,
                };
                let vel =
                    (groove_accent * level * self.rng.range_f32(0.82, 1.08)).clamp(0.05, 0.75);
                out.push(NoteEvent {
                    sample_offset: offset,
                    kind: perc_to_event(hp.perc),
                    midi_note: 42,
                    velocity: vel,
                    duration_samples: sample_rate / 20,
                    step: step as u8,
                });
            }
        }

        // Several gentle phrase-end / section-end fill types.
        if (is_section_end || (is_phrase_end && self.rng.chance(0.55))) && level > 0.35 {
            let fill_type = self.rng.range_usize(0, 4);
            match fill_type {
                0 => {
                    // Ghost snare pickup on step 14 or 15
                    let st = if self.rng.chance(0.5) { 14 } else { 15 };
                    let off = self.step_to_sample(st, bar_samples, sample_rate, 3.0);
                    out.push(NoteEvent {
                        sample_offset: off,
                        kind: EventKind::Snare,
                        midi_note: 38,
                        velocity: (0.42 * level).clamp(0.08, 0.55),
                        duration_samples: sample_rate / 6,
                        step: st as u8,
                    });
                }
                1 => {
                    // Soft double-kick pickup on steps 14 and 15
                    for &st in &[14usize, 15] {
                        if !kick_steps[st] {
                            let off = self.step_to_sample(st, bar_samples, sample_rate, 2.5);
                            out.push(NoteEvent {
                                sample_offset: off,
                                kind: EventKind::Kick,
                                midi_note: 36,
                                velocity: (0.58 * level).clamp(0.10, 0.72),
                                duration_samples: sample_rate / 5,
                                step: st as u8,
                            });
                        }
                    }
                }
                2 => {
                    // Soft rim-to-snare roll on steps 13, 14, 15
                    for &(st, k, v) in &[
                        (13usize, EventKind::RimShot, 0.32f32),
                        (14, EventKind::Snare, 0.40),
                        (15, EventKind::Snare, 0.48),
                    ] {
                        let off = self.step_to_sample(st, bar_samples, sample_rate, 2.5);
                        out.push(NoteEvent {
                            sample_offset: off,
                            kind: k,
                            midi_note: 38,
                            velocity: (v * level).clamp(0.08, 0.58),
                            duration_samples: sample_rate / 6,
                            step: st as u8,
                        });
                    }
                }
                _ => {
                    // Open hat lift on step 14 + soft ghost snare on 15
                    let off1 = self.step_to_sample(14, bar_samples, sample_rate, 3.0);
                    out.push(NoteEvent {
                        sample_offset: off1,
                        kind: EventKind::OpenHat,
                        midi_note: 46,
                        velocity: (0.46 * level).clamp(0.08, 0.60),
                        duration_samples: sample_rate / 4,
                        step: 14,
                    });
                    let off2 = self.step_to_sample(15, bar_samples, sample_rate, 2.5);
                    out.push(NoteEvent {
                        sample_offset: off2,
                        kind: EventKind::RimShot,
                        midi_note: 38,
                        velocity: (0.36 * level).clamp(0.08, 0.50),
                        duration_samples: sample_rate / 6,
                        step: 15,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn schedule_bass(
        &mut self,
        out: &mut BarEvents,
        chord_root_pc: u8,
        second_root_pc: Option<u8>,
        next_root_pc: u8,
        bar_samples: u32,
        sample_rate: u32,
        energy: f32,
        kick_steps: &[bool; 16],
        has_drums: bool,
    ) {
        let root1 = bass_root_midi(chord_root_pc);
        let next_root = bass_root_midi(next_root_pc);
        let base_vel = 0.68 * energy;

        // Beat 1: always play first chord's root.
        let step1_dur = (bar_samples as f32 * 0.44) as u32;
        out.push(NoteEvent {
            sample_offset: 0,
            kind: EventKind::BassNote,
            midi_note: root1,
            velocity: (base_vel * self.rng.range_f32(0.92, 1.04)).clamp(0.2, 0.9),
            duration_samples: step1_dur,
            step: 0,
        });

        // If split bar, play the second chord's root on beat 3 (step 8) so bass tracks the harmony.
        if let Some(r2_pc) = second_root_pc {
            let root2 = bass_root_midi(r2_pc);
            let off = self.step_to_sample(8, bar_samples, sample_rate, 3.0);
            out.push(NoteEvent {
                sample_offset: off,
                kind: EventKind::BassNote,
                midi_note: root2,
                velocity: (base_vel * 0.90 * self.rng.range_f32(0.92, 1.04)).clamp(0.2, 0.88),
                duration_samples: (bar_samples as f32 * 0.42) as u32,
                step: 8,
            });
            return;
        }

        // Mid-bar bass note locked to a kick hit (steps 6..=11) or beat 3 if no drums.
        let mut mid_step = None;
        if has_drums {
            for s in [10usize, 8, 7, 9, 6, 11] {
                if kick_steps[s] {
                    mid_step = Some(s);
                    break;
                }
            }
        } else if self.rng.chance(0.6) {
            mid_step = Some(8);
        }

        if let Some(s) = mid_step {
            let mid_note = match self.rng.range_usize(0, 5) {
                0 | 1 => root1,
                2 | 3 => {
                    if root1 + 7 <= BASS_MAX_MIDI {
                        root1 + 7
                    } else {
                        root1 - 5
                    }
                }
                _ => {
                    if root1 + 12 <= BASS_MAX_MIDI {
                        root1 + 12
                    } else {
                        root1 + 7
                    }
                }
            };
            let off = self.step_to_sample(s, bar_samples, sample_rate, 3.0);
            out.push(NoteEvent {
                sample_offset: off,
                kind: EventKind::BassNote,
                midi_note: mid_note.clamp(BASS_MIN_MIDI, BASS_MAX_MIDI),
                velocity: (base_vel * 0.84 * self.rng.range_f32(0.90, 1.05)).clamp(0.18, 0.85),
                duration_samples: (bar_samples as f32 * 0.25) as u32,
                step: s as u8,
            });
        }

        // Approach note on step 14 (or 12) leading into next bar's root.
        if next_root != root1 && self.rng.chance(0.55) {
            let approach_step = if self.rng.chance(0.7) { 14 } else { 12 };
            let dir: i32 = if next_root > root1 { -1 } else { 1 };
            let dist = if self.rng.chance(0.6) { 1 } else { 2 };
            let approach = (next_root as i32 + dir * dist)
                .clamp(BASS_MIN_MIDI as i32, BASS_MAX_MIDI as i32) as u8;
            let off = self.step_to_sample(approach_step, bar_samples, sample_rate, 3.0);
            out.push(NoteEvent {
                sample_offset: off,
                kind: EventKind::BassNote,
                midi_note: approach,
                velocity: (base_vel * 0.72).clamp(0.15, 0.78),
                duration_samples: (bar_samples as f32 * 0.14) as u32,
                step: approach_step as u8,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn schedule_melody(
        &mut self,
        out: &mut BarEvents,
        section: SectionKind,
        bar_in_section: u16,
        effective_key_pc: u8,
        bar_samples: u32,
        sample_rate: u32,
        energy: f32,
    ) {
        // Enforce sparsity: at least 1/3 of bars in melodic sections rest.
        let phrase_bar = (bar_in_section % 4) as usize;
        if self.bars_since_melody_rest >= 2 {
            self.bars_since_melody_rest = 0;
            return;
        }
        let rest_prob = match self.config.mood {
            Mood::Focus => {
                if phrase_bar == 3 {
                    0.72
                } else {
                    0.34
                }
            }
            Mood::Chill => {
                if phrase_bar == 3 {
                    0.52
                } else {
                    0.22
                }
            }
            Mood::Sleepy => {
                if phrase_bar == 3 {
                    0.78
                } else {
                    0.42
                }
            }
        };
        if self.rng.chance(rest_prob) {
            self.bars_since_melody_rest = 0;
            return;
        }
        self.bars_since_melody_rest += 1;

        // Pick motif A (for A/A2/Breakdown) or contrasting motif B (for B/B2).
        let use_b = matches!(section, SectionKind::B | SectionKind::B2);
        let (motif, motif_len, anchor) = if use_b {
            (
                self.config.motif_b,
                self.config.motif_b_len,
                self.config.motif_b_anchor as i32,
            )
        } else {
            (
                self.config.motif_a,
                self.config.motif_a_len,
                self.config.motif_a_anchor as i32,
            )
        };

        // 4-bar call-and-response phrasing:
        // bar 0 = statement (half 0), bar 1 = variation (half 1),
        // bar 2 = call repeat (half 0, transposed/varied), bar 3 = new ending (half 1, resolved).
        let motif_half = (phrase_bar % 2) as u8;
        let is_call_repeat = phrase_bar == 2;
        let is_new_ending = phrase_bar == 3;
        let is_a2 = section == SectionKind::A2;

        let transpose: i32 = if is_call_repeat {
            *self.rng.choose(&[-2, 0, 2, 3])
        } else if is_new_ending {
            *self.rng.choose(&[-3, -2, 0, 2])
        } else {
            0
        };

        let sixteenth_samples = bar_samples as f32 / 16.0;

        for (idx, &m) in motif.iter().enumerate().take(motif_len) {
            if m.step / 16 != motif_half {
                continue;
            }
            if self.rng.f32() > self.config.melody_density {
                continue;
            }

            let mut step = (m.step % 16) as usize;
            let mut contour = m.contour as i32;

            // Apply A2 development to motif A when returning in A2.
            if is_a2 {
                match self.config.a2_development {
                    A2Development::Inverted => contour = -contour,
                    A2Development::Displaced => step = (step + 2) % 16,
                    A2Development::NewEnding => {
                        if phrase_bar >= 2 && idx + 1 == motif_len {
                            contour = contour.clamp(-2, 2);
                        }
                    }
                    A2Development::Ornamented => {}
                }
            }

            // On bar 3 (new ending), gently pull final note toward anchor/resolution.
            if is_new_ending && idx + 1 == motif_len {
                contour /= 2;
            }

            let (chord_root_pc, chord_quality) = out.chord_at_step(step as u8);
            let is_strong_beat = step.is_multiple_of(4);

            let mut target = if self.prev_melody_leap.abs() > 4 {
                let resolve_dir = -self.prev_melody_leap.signum();
                self.prev_melody_midi + resolve_dir * 2
            } else {
                let raw = anchor + contour + transpose;
                let diff = raw - self.prev_melody_midi;
                if diff.abs() > 7 {
                    self.prev_melody_midi + diff.signum() * self.rng.range_i32_inclusive(2, 5)
                } else {
                    raw
                }
            };
            target = target.clamp(MELODY_MIN_MIDI as i32, MELODY_MAX_MIDI as i32);

            let midi = if is_strong_beat {
                nearest_chord_tone(
                    target,
                    chord_root_pc,
                    chord_quality,
                    MELODY_MIN_MIDI,
                    MELODY_MAX_MIDI,
                )
            } else {
                let use_penta = self.rng.chance(0.75);
                let cand = nearest_scale_tone(
                    target,
                    effective_key_pc,
                    self.config.is_minor,
                    use_penta,
                    MELODY_MIN_MIDI,
                    MELODY_MAX_MIDI,
                );
                if is_consonant_over_chord(cand, chord_root_pc, chord_quality) {
                    cand
                } else {
                    nearest_chord_tone(
                        target,
                        chord_root_pc,
                        chord_quality,
                        MELODY_MIN_MIDI,
                        MELODY_MAX_MIDI,
                    )
                }
            };

            self.prev_melody_leap = midi as i32 - self.prev_melody_midi;
            self.prev_melody_midi = midi as i32;

            let offset = self.step_to_sample(step, bar_samples, sample_rate, 6.0);
            let dur = (m.dur_steps as f32 * sixteenth_samples * 0.92) as u32;
            let vel = (m.velocity * energy * self.rng.range_f32(0.88, 1.08)).clamp(0.18, 0.78);

            out.push(NoteEvent {
                sample_offset: offset,
                kind: EventKind::MelodyNote,
                midi_note: midi,
                velocity: vel,
                duration_samples: dur.max(sample_rate / 16),
                step: step as u8,
            });

            // Subtle passing ornament in A2 Ornamented mode (only on an available weak step).
            if is_a2
                && self.config.a2_development == A2Development::Ornamented
                && step + 2 < 16
                && !(step + 2).is_multiple_of(4)
                && self.rng.chance(0.32)
            {
                let orn_step = (step + 2) as u8;
                let (orn_root, orn_qual) = out.chord_at_step(orn_step);
                let orn_target = (midi as i32 + if self.rng.chance(0.5) { 2 } else { -2 })
                    .clamp(MELODY_MIN_MIDI as i32, MELODY_MAX_MIDI as i32);
                let cand = nearest_scale_tone(
                    orn_target,
                    effective_key_pc,
                    self.config.is_minor,
                    true,
                    MELODY_MIN_MIDI,
                    MELODY_MAX_MIDI,
                );
                let orn_midi = if is_consonant_over_chord(cand, orn_root, orn_qual) {
                    cand
                } else {
                    nearest_chord_tone(
                        orn_target,
                        orn_root,
                        orn_qual,
                        MELODY_MIN_MIDI,
                        MELODY_MAX_MIDI,
                    )
                };
                let orn_off = self.step_to_sample(orn_step as usize, bar_samples, sample_rate, 5.0);
                out.push(NoteEvent {
                    sample_offset: orn_off,
                    kind: EventKind::MelodyNote,
                    midi_note: orn_midi,
                    velocity: (vel * 0.72).clamp(0.15, 0.60),
                    duration_samples: (sixteenth_samples * 1.8) as u32,
                    step: orn_step,
                });
            }
        }
    }
}

#[inline]
fn perc_to_event(p: PercKind) -> EventKind {
    match p {
        PercKind::Hat => EventKind::ClosedHat,
        PercKind::Shaker => EventKind::Shaker,
        PercKind::Ride => EventKind::Ride,
    }
}

fn generate_tune_config(seed: u64, mood: Mood, history: &TuneHistory, rng: &mut Rng) -> TuneConfig {
    // 1. Pick key (0..12), avoiding previous key.
    let mut key_pc = rng.range_usize(0, 12) as u8;
    if let Some(prev) = history.last_key
        && key_pc == prev
    {
        key_pc = (key_pc + rng.range_usize(1, 12) as u8) % 12;
    }

    // 2. Pick progression A not used in the last 6 tunes.
    let mut eligible_a = [0usize; 64];
    let mut eligible_a_len = 0usize;
    for i in 0..PROGRESSIONS.len() {
        if !history.used_progression_recently(i) {
            eligible_a[eligible_a_len] = i;
            eligible_a_len += 1;
        }
    }
    let progression_idx = if eligible_a_len > 0 {
        eligible_a[rng.range_usize(0, eligible_a_len)]
    } else {
        rng.range_usize(0, PROGRESSIONS.len())
    };
    let prog_a = &PROGRESSIONS[progression_idx];
    let is_minor = prog_a.is_minor;
    let a_start_root = prog_a.chords[0].root_offset;

    // 3. Pick progression B: same mode, different from A, different starting chord,
    //    and not used in the last 6 tunes.
    let mut eligible_b = [0usize; 64];
    let mut eligible_b_len = 0usize;
    for (i, p) in PROGRESSIONS.iter().enumerate() {
        if i != progression_idx
            && p.is_minor == is_minor
            && p.chords[0].root_offset != a_start_root
            && !history.used_progression_recently(i)
        {
            eligible_b[eligible_b_len] = i;
            eligible_b_len += 1;
        }
    }
    // Fallback if all non-recent same-mode progressions share starting chord (shouldn't happen with 40).
    if eligible_b_len == 0 {
        for (i, p) in PROGRESSIONS.iter().enumerate() {
            if i != progression_idx
                && p.is_minor == is_minor
                && p.chords[0].root_offset != a_start_root
            {
                eligible_b[eligible_b_len] = i;
                eligible_b_len += 1;
            }
        }
    }
    let progression_b_idx = eligible_b[rng.range_usize(0, eligible_b_len)];

    // 4. Pick tempo respecting mood range and >= 4 BPM gap from previous tune where possible.
    let (bpm_lo, bpm_hi) = match mood {
        Mood::Focus => (68.0f32, 84.0f32),
        Mood::Chill => (66.0f32, 84.0f32),
        Mood::Sleepy => (60.0f32, 68.0f32),
    };
    let bpm = pick_bpm_with_gap(bpm_lo, bpm_hi, history.last_bpm, rng);

    let triplet_feel = rng.chance(0.18);
    let keys_led = rng.chance(0.18);

    let (swing, filter_cutoff_hz, melody_density) = match mood {
        Mood::Focus => (
            if triplet_feel {
                0.667
            } else {
                rng.range_f32(0.54, 0.59)
            },
            rng.range_f32(5600.0, 7400.0),
            rng.range_f32(0.72, 0.86),
        ),
        Mood::Chill => (
            if triplet_feel {
                0.667
            } else {
                rng.range_f32(0.56, 0.62)
            },
            rng.range_f32(5200.0, 7000.0),
            rng.range_f32(0.82, 0.96),
        ),
        Mood::Sleepy => (
            if triplet_feel {
                0.667
            } else {
                rng.range_f32(0.54, 0.58)
            },
            rng.range_f32(3600.0, 4700.0),
            rng.range_f32(0.62, 0.78),
        ),
    };

    // 5. Pick instruments avoiding previous tune's chord & lead instruments.
    let chord_instrument = pick_excluding(&ALL_CHORD_INSTRUMENTS, history.last_chord_inst, rng);
    let lead_instrument = pick_excluding(&ALL_LEAD_INSTRUMENTS, history.last_lead_inst, rng);
    let bass_instrument = *rng.choose(&ALL_BASS_INSTRUMENTS);

    // 6. Pick drum kit, groove (avoiding previous), and hat patterns.
    let drum_kit_kind = *rng.choose(&ALL_DRUM_KITS);
    let groove_idx = pick_index_excluding(GROOVES.len(), history.last_groove, rng);
    let hat_pattern_idx = rng.range_usize(0, HAT_PATTERNS.len());
    let hat_pattern_a2_idx = pick_index_excluding(HAT_PATTERNS.len(), Some(hat_pattern_idx), rng);

    let (drum_enabled, drum_level) = match mood {
        Mood::Focus => (true, rng.range_f32(0.82, 0.95)),
        Mood::Chill => (true, rng.range_f32(0.80, 0.95)),
        Mood::Sleepy => {
            if rng.chance(0.48) {
                (false, 0.0)
            } else {
                (true, rng.range_f32(0.32, 0.48))
            }
        }
    };

    let drum_kit = match drum_kit_kind {
        DrumKitKind::DustyBoomBap => DrumKitParams {
            kind: drum_kit_kind,
            kick_base_hz: rng.range_f32(47.0, 54.0),
            kick_decay: rng.range_f32(0.19, 0.25),
            snare_rim_blend: rng.range_f32(0.15, 0.45),
            snare_tone_hz: rng.range_f32(170.0, 200.0),
            hat_brightness: rng.range_f32(0.55, 0.80),
            drum_level,
            enabled: drum_enabled,
        },
        DrumKitKind::WoodyRim => DrumKitParams {
            kind: drum_kit_kind,
            kick_base_hz: rng.range_f32(52.0, 58.0),
            kick_decay: rng.range_f32(0.16, 0.21),
            snare_rim_blend: rng.range_f32(0.65, 0.92),
            snare_tone_hz: rng.range_f32(195.0, 225.0),
            hat_brightness: rng.range_f32(0.62, 0.88),
            drum_level,
            enabled: drum_enabled,
        },
        DrumKitKind::MellowBrush => DrumKitParams {
            kind: drum_kit_kind,
            kick_base_hz: rng.range_f32(45.0, 51.0),
            kick_decay: rng.range_f32(0.20, 0.26),
            snare_rim_blend: rng.range_f32(0.05, 0.25),
            snare_tone_hz: rng.range_f32(160.0, 185.0),
            hat_brightness: rng.range_f32(0.45, 0.68),
            drum_level,
            enabled: drum_enabled,
        },
    };

    // 7. Pick song structure (avoiding previous) and calibrate bars so tune is 125..225 s
    //    (strictly within 110..250 s at any tempo).
    let structure_idx = pick_index_excluding(STRUCTURES.len(), history.last_structure, rng);
    let structure = &STRUCTURES[structure_idx];
    let mut sections = [SectionSpec {
        kind: SectionKind::Outro,
        bars: 4,
        key_shift: 0,
    }; MAX_SECTIONS];
    let num_sections = structure.sections.len().min(MAX_SECTIONS);
    sections[..num_sections].copy_from_slice(&structure.sections[..num_sections]);

    // Ensure main sections are at least as long as 8 bars when paired with 8-bar progressions,
    // and adjust total length so duration is always well inside 110..250 seconds.
    let mut total_bars: u16 = sections[..num_sections].iter().map(|s| s.bars).sum();
    while (total_bars as f32) * 240.0 / bpm < 130.0 {
        let mut grew = false;
        for sec in &mut sections[..num_sections] {
            if matches!(sec.kind, SectionKind::A | SectionKind::B | SectionKind::A2)
                && sec.bars < 16
            {
                sec.bars += 4;
                total_bars += 4;
                grew = true;
                if (total_bars as f32) * 240.0 / bpm >= 140.0 {
                    break;
                }
            }
        }
        if !grew {
            break;
        }
    }
    while (total_bars as f32) * 240.0 / bpm > 225.0 {
        let mut shrunk = false;
        for sec in &mut sections[..num_sections] {
            if matches!(
                sec.kind,
                SectionKind::Breakdown | SectionKind::B2 | SectionKind::A2 | SectionKind::B
            ) && sec.bars > 4
            {
                sec.bars -= 4;
                total_bars -= 4;
                shrunk = true;
                if (total_bars as f32) * 240.0 / bpm <= 215.0 {
                    break;
                }
            }
        }
        if !shrunk {
            break;
        }
    }

    // 8. Generate contrasting A and B motifs (different templates & contrasting register).
    let motif_a_template = rng.range_usize(0, MOTIF_TEMPLATES.len());
    let motif_b_template = pick_index_excluding(MOTIF_TEMPLATES.len(), Some(motif_a_template), rng);
    let (motif_a, motif_a_len) = generate_motif(motif_a_template, rng);
    let (motif_b, motif_b_len) = generate_motif(motif_b_template, rng);

    let motif_a_anchor = rng.range_i32_inclusive(71, 78) as u8;
    let motif_b_anchor = if motif_a_anchor <= 74 {
        (motif_a_anchor + rng.range_i32_inclusive(3, 6) as u8).min(82)
    } else {
        (motif_a_anchor - rng.range_i32_inclusive(3, 5) as u8).max(70)
    };

    let a2_development = match rng.range_usize(0, 4) {
        0 => A2Development::Ornamented,
        1 => A2Development::Inverted,
        2 => A2Development::Displaced,
        _ => A2Development::NewEnding,
    };

    // 9. Distinct comping styles for A, B, and A2.
    let comping_a = *rng.choose(&ALL_COMPING_STYLES);
    let comping_b = pick_excluding(&ALL_COMPING_STYLES, Some(comping_a), rng);
    let comping_a2 = pick_excluding(&ALL_COMPING_STYLES, Some(comping_b), rng);

    TuneConfig {
        seed,
        mood,
        key_pc,
        is_minor,
        progression_idx,
        progression_b_idx,
        breakdown_uses_b: rng.chance(0.5),
        bpm,
        swing,
        triplet_feel,
        keys_led,
        chord_instrument,
        lead_instrument,
        bass_instrument,
        keys_brightness: rng.range_f32(0.48, 0.84),
        keys_tremolo_rate: rng.range_f32(3.2, 5.2),
        keys_tremolo_depth: rng.range_f32(0.10, 0.24),
        filter_cutoff_hz,
        wow_depth_ms: rng.range_f32(0.6, 1.4),
        reverb_wet: rng.range_f32(0.15, 0.24),
        delay_wet: rng.range_f32(0.18, 0.28),
        delay_dotted_eighth: rng.chance(0.75),
        drum_kit,
        groove_idx,
        hat_pattern_idx,
        hat_pattern_a2_idx,
        structure_idx,
        sections,
        num_sections,
        total_bars,
        motif_a_template,
        motif_a,
        motif_a_len,
        motif_a_anchor,
        motif_b_template,
        motif_b,
        motif_b_len,
        motif_b_anchor,
        a2_development,
        melody_density,
        comping_a,
        comping_b,
        comping_a2,
    }
}

fn pick_bpm_with_gap(lo: f32, hi: f32, prev: Option<f32>, rng: &mut Rng) -> f32 {
    let Some(p) = prev else {
        return rng.range_f32(lo, hi);
    };
    let lower_hi = (p - 4.0).min(hi);
    let upper_lo = (p + 4.0).max(lo);
    let low_span = (lower_hi - lo).max(0.0);
    let high_span = (hi - upper_lo).max(0.0);
    let total = low_span + high_span;
    if total <= 0.01 {
        // Range too tight (e.g. Sleepy near center 64.0): pick the farthest endpoint.
        if (p - lo).abs() >= (hi - p).abs() {
            lo
        } else {
            hi
        }
    } else {
        let pick = rng.range_f32(0.0, total);
        if pick < low_span {
            lo + pick
        } else {
            upper_lo + (pick - low_span)
        }
    }
}

fn pick_excluding<T: Copy + PartialEq>(pool: &[T], exclude: Option<T>, rng: &mut Rng) -> T {
    let idx = rng.range_usize(0, pool.len());
    if let Some(ex) = exclude
        && pool[idx] == ex
        && pool.len() > 1
    {
        return pool[(idx + 1 + rng.range_usize(0, pool.len() - 1)) % pool.len()];
    }
    pool[idx]
}

fn pick_index_excluding(len: usize, exclude: Option<usize>, rng: &mut Rng) -> usize {
    let idx = rng.range_usize(0, len);
    if let Some(ex) = exclude
        && idx == ex
        && len > 1
    {
        return (idx + 1 + rng.range_usize(0, len - 1)) % len;
    }
    idx
}

/// Generates a 2-bar (32-sixteenth) sparse melodic motif from the given template index.
fn generate_motif(template_idx: usize, rng: &mut Rng) -> ([MotifNote; 8], usize) {
    let tpl = MOTIF_TEMPLATES[template_idx % MOTIF_TEMPLATES.len()];
    let mut notes = [MotifNote {
        step: 0,
        contour: 0,
        dur_steps: 4,
        velocity: 0.55,
    }; 8];

    let mut cur_contour: i8 = rng.range_i32_inclusive(-2, 2) as i8;
    let len = tpl.len().min(8);
    for i in 0..len {
        let (step, dur) = tpl[i];
        if i > 0 {
            let delta = *rng.choose(&[-3, -2, -1, 0, 1, 2, 3, -5, 5]);
            cur_contour = (cur_contour + delta).clamp(-7, 7);
        }
        notes[i] = MotifNote {
            step,
            contour: cur_contour,
            dur_steps: dur,
            velocity: rng.range_f32(0.44, 0.64),
        };
    }

    (notes, len)
}

pub fn progression_len(idx: usize) -> usize {
    PROGRESSIONS[idx % PROGRESSIONS.len()].chords.len()
}

pub fn is_valid_melody_note(midi: u8) -> bool {
    (MELODY_MIN_MIDI..=MELODY_MAX_MIDI).contains(&midi)
}

pub fn is_strong_beat_chord_tone(midi: u8, root_pc: u8, quality: theory::ChordQuality) -> bool {
    theory::is_chord_tone(midi, root_pc, quality)
}
