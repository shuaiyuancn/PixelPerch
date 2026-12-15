use super::composer::{
    ALL_BASS_INSTRUMENTS, ALL_CHORD_INSTRUMENTS, ALL_COMPING_STYLES, ALL_DRUM_KITS,
    ALL_LEAD_INSTRUMENTS, BarEvents, Composer, EventKind, GROOVES, HAT_PATTERNS, MELODY_MAX_MIDI,
    MELODY_MIN_MIDI, MOTIF_TEMPLATES, NoteEvent, STRUCTURES, SectionKind, TuneHistory,
};
use super::engine::Engine;
use super::synth::Synth;
use super::theory::{
    ALL_QUALITIES, ChordQuality, Mood, PROGRESSIONS, VOICING_MAX_MIDI, VOICING_MIN_MIDI,
    is_chord_tone, is_consonant_over_chord, is_valid_voicing, voice_chord,
};

const SR: u32 = 32_000;

#[test]
fn determinism_same_seed_identical_different_seeds_differ() {
    let frames = (SR as usize) * 8; // 8 seconds
    let mut a = vec![0.0f32; frames * 2];
    let mut b = vec![0.0f32; frames * 2];
    let mut c = vec![0.0f32; frames * 2];

    Engine::new(42, SR).render(&mut a);
    Engine::new(42, SR).render(&mut b);
    Engine::new(43, SR).render(&mut c);

    assert_eq!(a, b, "same seed must produce identical output");

    let diff_energy: f64 = a
        .iter()
        .zip(c.iter())
        .map(|(&x, &y)| {
            let d = (x - y) as f64;
            d * d
        })
        .sum();
    assert!(
        diff_energy > 10.0,
        "different seeds should produce substantially different audio (diff_energy={diff_energy})"
    );
}

#[test]
fn odd_block_sizes_equal_single_block() {
    let total_frames = (SR as usize) * 6; // 6 seconds
    let mut one_shot = vec![0.0f32; total_frames * 2];
    Engine::new(1337, SR).render(&mut one_shot);

    let mut chunked = vec![0.0f32; total_frames * 2];
    let mut eng = Engine::new(1337, SR);
    let block_sizes = [1usize, 7, 13, 37, 128, 257, 511, 1023, 2048, 333];
    let mut pos_frames = 0usize;
    let mut bi = 0usize;
    while pos_frames < total_frames {
        let n = block_sizes[bi % block_sizes.len()].min(total_frames - pos_frames);
        eng.render(&mut chunked[pos_frames * 2..(pos_frames + n) * 2]);
        pos_frames += n;
        bi += 1;
    }

    assert_eq!(
        one_shot, chunked,
        "rendering in odd block sizes must equal rendering in one block"
    );
}

#[test]
fn ten_minutes_each_mood_finite_bounded_not_silent() {
    let chunk_frames = 4096usize;
    let total_seconds = 600usize; // 10 minutes
    let total_frames = (SR as usize) * total_seconds;
    let max_silent_frames = (SR as usize) * 6; // 6 seconds

    for mood in [Mood::Focus, Mood::Chill, Mood::Sleepy] {
        let mut eng = Engine::with_mood(9001 + mood.to_u32() as u64, SR, mood);
        // Disable crackle/rain so we verify the music itself never goes silent for >6s.
        eng.set_crackle(false);
        eng.set_rain(false);

        let mut buf = vec![0.0f32; chunk_frames * 2];
        let mut rendered = 0usize;
        let mut max_abs = 0.0f32;
        let mut silent_run = 0usize;
        let mut max_silent_run = 0usize;

        while rendered < total_frames {
            let n = chunk_frames.min(total_frames - rendered);
            let slice = &mut buf[..n * 2];
            eng.render(slice);

            for f in 0..n {
                let l = slice[f * 2];
                let r = slice[f * 2 + 1];
                assert!(
                    l.is_finite() && r.is_finite(),
                    "non-finite sample in mood {mood:?} at frame {}",
                    rendered + f
                );
                let peak = l.abs().max(r.abs());
                if peak > max_abs {
                    max_abs = peak;
                }
                assert!(
                    peak <= 0.9501,
                    "sample exceeded 0.95 ceiling ({peak}) in mood {mood:?}"
                );
                if peak < 1e-4 {
                    silent_run += 1;
                    if silent_run > max_silent_run {
                        max_silent_run = silent_run;
                    }
                } else {
                    silent_run = 0;
                }
            }
            rendered += n;
        }

        assert!(
            max_abs > 0.10,
            "mood {mood:?} produced unexpectedly quiet output (max_abs={max_abs})"
        );
        assert!(
            max_silent_run <= max_silent_frames,
            "mood {mood:?} was silent for {:.2}s (> 6.0s)",
            max_silent_run as f64 / SR as f64
        );
    }
}

#[test]
fn every_chord_voicing_in_range_and_valid() {
    // Exhaustive check across all 12 roots, all qualities, and transitions.
    for root in 0..12u8 {
        for &q in &ALL_QUALITIES {
            let v = voice_chord(root, q, None);
            assert!(
                is_valid_voicing(&v, q),
                "invalid initial voicing {v:?} for root={root}, quality={q:?}"
            );
            for &note in &v {
                assert!(
                    (VOICING_MIN_MIDI..=VOICING_MAX_MIDI).contains(&note),
                    "note {note} out of voicing range"
                );
            }
            // Voice-lead into every other root & quality.
            for next_root in 0..12u8 {
                for &next_q in &ALL_QUALITIES {
                    let v2 = voice_chord(next_root, next_q, Some(&v));
                    assert!(
                        is_valid_voicing(&v2, next_q),
                        "invalid led voicing {v2:?} for root={next_root}, quality={next_q:?} from {v:?}"
                    );
                }
            }
        }
    }

    // Also verify every progression in every key.
    assert!(PROGRESSIONS.len() >= 12);
    for key in 0..12u8 {
        for prog in PROGRESSIONS {
            let mut prev = None;
            for chord in prog.chords {
                let root = (key + chord.root_offset) % 12;
                let v = voice_chord(root, chord.quality, prev.as_ref());
                assert!(is_valid_voicing(&v, chord.quality));
                prev = Some(v);
            }
        }
    }
}

#[test]
fn melody_strong_beat_notes_are_chord_tones_and_sparse() {
    let mut bar_events = BarEvents::empty();
    let mut total_strong_notes = 0usize;
    let mut total_melody_eligible_bars = 0usize;
    let mut total_resting_bars = 0usize;

    for seed in 1..=20u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let mut comp = Composer::new(seed * 7919, mood, None, None);
        while !comp.is_finished() {
            comp.generate_next_bar(SR, &mut bar_events);
            let eligible = matches!(
                bar_events.section,
                SectionKind::A | SectionKind::B | SectionKind::A2
            );
            let mut had_melody = false;
            for i in 0..bar_events.len {
                let ev = bar_events.events[i];
                if ev.kind == EventKind::MelodyNote {
                    had_melody = true;
                    assert!(
                        (MELODY_MIN_MIDI..=MELODY_MAX_MIDI).contains(&ev.midi_note),
                        "melody note {} out of range [{}, {}]",
                        ev.midi_note,
                        MELODY_MIN_MIDI,
                        MELODY_MAX_MIDI
                    );
                    if ev.step.is_multiple_of(4) {
                        total_strong_notes += 1;
                        let (c_root, c_qual) = bar_events.chord_at_step(ev.step);
                        assert!(
                            is_chord_tone(ev.midi_note, c_root, c_qual),
                            "strong-beat melody note {} at step {} is not a chord tone of root_pc={} {:?}",
                            ev.midi_note,
                            ev.step,
                            c_root,
                            c_qual
                        );
                    }
                }
            }
            if eligible {
                total_melody_eligible_bars += 1;
                if !had_melody {
                    total_resting_bars += 1;
                }
            }
        }
    }

    assert!(
        total_strong_notes > 50,
        "expected substantial strong-beat melody notes, got {total_strong_notes}"
    );
    let rest_ratio = total_resting_bars as f64 / total_melody_eligible_bars as f64;
    assert!(
        rest_ratio >= 0.33,
        "melody must rest in at least 1/3 of bars (got {:.1}%)",
        rest_ratio * 100.0
    );
}

#[test]
fn tunes_keep_changing_without_repeating_key_or_progression() {
    let mut eng = Engine::new(777, SR);
    let mut seen_tunes = vec![(
        eng.tune_index(),
        eng.current_tune().key_pc,
        eng.current_tune().progression_idx,
    )];

    let chunk_frames = 4096usize;
    let mut buf = vec![0.0f32; chunk_frames * 2];
    // Render ~12 minutes: should cross at least 3 tune boundaries.
    let total_frames = (SR as usize) * 720;
    let mut rendered = 0usize;
    while rendered < total_frames {
        eng.render(&mut buf);
        rendered += chunk_frames;
        let idx = eng.tune_index();
        if idx != seen_tunes.last().unwrap().0 {
            let cur = (
                idx,
                eng.current_tune().key_pc,
                eng.current_tune().progression_idx,
            );
            let prev = *seen_tunes.last().unwrap();
            assert_ne!(cur.1, prev.1, "consecutive tune repeated key_pc={}", cur.1);
            assert_ne!(
                cur.2, prev.2,
                "consecutive tune repeated progression_idx={}",
                cur.2
            );
            seen_tunes.push(cur);
        }
    }

    assert!(
        seen_tunes.len() >= 4,
        "expected at least 4 distinct tunes over 12 minutes, got {}",
        seen_tunes.len()
    );
}

#[test]
fn next_tune_has_no_click_or_large_jump() {
    let mut eng = Engine::new(2025, SR);
    // Warm up into main section (25 seconds).
    let mut warm = vec![0.0f32; (SR as usize) * 25 * 2];
    eng.render(&mut warm);

    // Trigger next_tune and capture 2.5 seconds across the 1s fade-out + new tune start.
    eng.next_tune();
    let cap_frames = (SR as usize) * 5 / 2;
    let mut cap = vec![0.0f32; cap_frames * 2];
    eng.render(&mut cap);

    assert!(
        eng.tune_index() >= 1,
        "next_tune should have transitioned to tune_index >= 1"
    );

    let mut prev_l = warm[warm.len() - 2];
    let mut prev_r = warm[warm.len() - 1];
    let mut max_jump = 0.0f32;

    for f in 0..cap_frames {
        let l = cap[f * 2];
        let r = cap[f * 2 + 1];
        let jump = (l - prev_l).abs().max((r - prev_r).abs());
        if jump > max_jump {
            max_jump = jump;
        }
        prev_l = l;
        prev_r = r;
    }

    assert!(
        max_jump < 0.18,
        "next_tune() produced a large sample-to-sample jump: {max_jump}"
    );
}

#[test]
fn loudness_consistent_across_seeds() {
    // Measure RMS over 30 seconds of the main section (starting at 30s in) across 10 seeds.
    let skip_frames = (SR as usize) * 30;
    let measure_frames = (SR as usize) * 30;
    let chunk_frames = 4096usize;
    let mut buf = vec![0.0f32; chunk_frames * 2];

    let mut rms_db_values = Vec::new();
    for seed in 1..=10u64 {
        let mut eng = Engine::with_mood(seed * 101 + 7, SR, Mood::Focus);
        // Skip intro into main section.
        let mut skipped = 0usize;
        while skipped < skip_frames {
            let n = chunk_frames.min(skip_frames - skipped);
            eng.render(&mut buf[..n * 2]);
            skipped += n;
        }
        // Measure RMS over 30s of main section.
        let mut sum_sq = 0.0f64;
        let mut measured = 0usize;
        while measured < measure_frames {
            let n = chunk_frames.min(measure_frames - measured);
            let slice = &mut buf[..n * 2];
            eng.render(slice);
            for &s in slice.iter() {
                sum_sq += (s as f64) * (s as f64);
            }
            measured += n;
        }
        let rms = (sum_sq / (measure_frames * 2) as f64).sqrt();
        let db = 20.0 * rms.max(1e-9).log10();
        rms_db_values.push(db);
    }

    let min_db = rms_db_values.iter().copied().fold(f64::INFINITY, f64::min);
    let max_db = rms_db_values
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let spread = max_db - min_db;

    assert!(
        spread <= 3.0,
        "RMS spread across 10 seeds is {spread:.2} dB (> 3.0 dB): {rms_db_values:?}"
    );
}

#[test]
fn weak_beat_melody_notes_do_not_clash_by_semitone_with_chord() {
    // Explicit check: A natural (MIDI 69, pc 9) clashes by 1 semitone with Ab (pc 8, b3 of Fm9).
    assert!(!is_consonant_over_chord(69, 5, ChordQuality::Min9));
    // G (MIDI 67, pc 7) is the 9th of Fm9 (chord tone) -> consonant.
    assert!(is_consonant_over_chord(67, 5, ChordQuality::Min9));

    let mut bar_events = BarEvents::empty();
    let mut weak_notes_checked = 0usize;

    for seed in 1..=30u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let mut comp = Composer::new(seed * 10_007, mood, None, None);
        while !comp.is_finished() {
            comp.generate_next_bar(SR, &mut bar_events);
            for i in 0..bar_events.len {
                let ev = bar_events.events[i];
                if ev.kind == EventKind::MelodyNote && !ev.step.is_multiple_of(4) {
                    weak_notes_checked += 1;
                    let (c_root, c_qual) = bar_events.chord_at_step(ev.step);
                    assert!(
                        is_consonant_over_chord(ev.midi_note, c_root, c_qual),
                        "weak-beat melody note {} clashes by semitone with chord root_pc={} {:?}",
                        ev.midi_note,
                        c_root,
                        c_qual
                    );
                }
            }
        }
    }

    assert!(
        weak_notes_checked > 50,
        "expected substantial weak-beat melody notes, got {weak_notes_checked}"
    );
}

#[test]
fn final_bar_resolves_to_held_tonic_with_soft_bass_root() {
    let mut bar_events = BarEvents::empty();

    for seed in 1..=20u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let mut comp = Composer::new(seed * 3571, mood, None, None);
        let last_sec = comp.config.sections[comp.config.num_sections - 1];
        let key_pc = (comp.config.key_pc + last_sec.key_shift) % 12;
        let expected_quality = if comp.config.is_minor {
            ChordQuality::Min9
        } else {
            ChordQuality::Maj9
        };

        while !comp.is_finished() {
            comp.generate_next_bar(SR, &mut bar_events);
        }

        // `bar_events` now holds the final bar of the tune.
        assert_eq!(
            bar_events.chord_root_pc, key_pc,
            "final bar must resolve to tonic key_pc={key_pc}"
        );
        assert_eq!(
            bar_events.chord_spec.quality, expected_quality,
            "final bar must use tonic quality {expected_quality:?}"
        );
        assert!(is_valid_voicing(&bar_events.voicing, expected_quality));

        let mut keys_count = 0usize;
        let mut bass_count = 0usize;
        for ev in bar_events.events.iter().take(bar_events.len) {
            match ev.kind {
                EventKind::KeysNote => keys_count += 1,
                EventKind::BassNote => {
                    bass_count += 1;
                    assert_eq!(
                        ev.midi_note % 12,
                        key_pc,
                        "final bar bass note must be tonic root"
                    );
                }
                EventKind::PadNote => {}
                other => panic!("unexpected event {other:?} in final bar"),
            }
        }
        assert_eq!(
            keys_count, 4,
            "final bar must have one held 4-note strummed chord"
        );
        assert_eq!(bass_count, 1, "final bar must have one soft bass root");
    }
}

#[test]
fn ambience_continues_through_next_tune_fade() {
    let mut eng = Engine::new(303, SR);
    eng.set_rain(true);
    eng.set_crackle(true);

    // Warm up 5 seconds so rain ramp is at 1.0.
    let mut warm = vec![0.0f32; (SR as usize) * 5 * 2];
    eng.render(&mut warm);

    // Trigger next_tune and capture 1.5 seconds across the music zero-point at ~1.0s.
    eng.next_tune();
    let cap_frames = (SR as usize) * 3 / 2;
    let mut cap = vec![0.0f32; cap_frames * 2];
    eng.render(&mut cap);

    // Measure RMS in the 50ms window right around the 1.0s music zero-point (0.975s .. 1.025s).
    let start = ((SR as f32 * 0.975) as usize) * 2;
    let end = ((SR as f32 * 1.025) as usize) * 2;
    let slice = &cap[start..end];
    let rms =
        (slice.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / slice.len() as f64).sqrt();
    assert!(
        rms > 0.002,
        "rain/crackle ambience should remain audible through tune fade (rms={rms})"
    );
}

#[test]
fn b_section_differs_from_a_in_progression_and_motif() {
    let mut history = TuneHistory::new();
    for seed in 1..=40u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let comp = Composer::new_with_history(seed * 2027, mood, &mut history);
        let cfg = &comp.config;
        let prog_a = &PROGRESSIONS[cfg.progression_idx];
        let prog_b = &PROGRESSIONS[cfg.progression_b_idx];

        assert_ne!(
            cfg.progression_idx, cfg.progression_b_idx,
            "B must have a different progression from A"
        );
        assert_eq!(
            prog_a.is_minor, prog_b.is_minor,
            "B must be in the same mode as A"
        );
        assert_ne!(
            prog_a.chords[0].root_offset, prog_b.chords[0].root_offset,
            "B must start on a different chord than A"
        );
        assert_ne!(
            cfg.motif_a_template, cfg.motif_b_template,
            "B must use a different motif rhythm template than A"
        );
        assert_ne!(
            cfg.motif_a_anchor, cfg.motif_b_anchor,
            "B must contrast in register with A"
        );
    }
}

#[test]
fn history_rules_hold_over_60_consecutive_tunes_per_mood() {
    for mood in [Mood::Focus, Mood::Chill, Mood::Sleepy] {
        let mut history = TuneHistory::new();
        let mut recent_progs: Vec<(usize, usize)> = Vec::new();
        let mut prev_cfg: Option<super::composer::TuneConfig> = None;

        for i in 0..60u64 {
            let comp = Composer::new_with_history(
                (i + 1) * 9973 + mood.to_u32() as u64 * 100_003,
                mood,
                &mut history,
            );
            let cfg = comp.config;

            // Neither A nor B progression may appear in the last 6 tunes.
            let window_start = recent_progs.len().saturating_sub(6);
            for &(pa, pb) in &recent_progs[window_start..] {
                assert_ne!(
                    cfg.progression_idx, pa,
                    "tune {i} ({mood:?}) reused progression_a from last 6 tunes"
                );
                assert_ne!(
                    cfg.progression_idx, pb,
                    "tune {i} ({mood:?}) reused progression_b as A from last 6 tunes"
                );
                assert_ne!(
                    cfg.progression_b_idx, pa,
                    "tune {i} ({mood:?}) reused progression_a as B from last 6 tunes"
                );
                assert_ne!(
                    cfg.progression_b_idx, pb,
                    "tune {i} ({mood:?}) reused progression_b from last 6 tunes"
                );
            }

            if let Some(prev) = prev_cfg {
                assert_ne!(cfg.key_pc, prev.key_pc, "consecutive tunes repeated key");
                assert_ne!(
                    cfg.chord_instrument, prev.chord_instrument,
                    "consecutive tunes repeated chord instrument"
                );
                assert_ne!(
                    cfg.lead_instrument, prev.lead_instrument,
                    "consecutive tunes repeated lead instrument"
                );
                assert_ne!(
                    cfg.groove_idx, prev.groove_idx,
                    "consecutive tunes repeated groove"
                );
                assert_ne!(
                    cfg.structure_idx, prev.structure_idx,
                    "consecutive tunes repeated structure"
                );
                if mood != Mood::Sleepy {
                    assert!(
                        (cfg.bpm - prev.bpm).abs() >= 3.99,
                        "consecutive {mood:?} tunes had BPM gap < 4 ({} -> {})",
                        prev.bpm,
                        cfg.bpm
                    );
                }
            }

            recent_progs.push((cfg.progression_idx, cfg.progression_b_idx));
            prev_cfg = Some(cfg);
        }
    }
}

#[test]
fn every_pool_entry_is_reachable_over_many_seeds() {
    let mut seen_prog = vec![false; PROGRESSIONS.len()];
    let mut seen_groove = vec![false; GROOVES.len()];
    let mut seen_hat = vec![false; HAT_PATTERNS.len()];
    let mut seen_motif = vec![false; MOTIF_TEMPLATES.len()];
    let mut seen_comp = vec![false; ALL_COMPING_STYLES.len()];
    let mut seen_struct = vec![false; STRUCTURES.len()];
    let mut seen_chord = vec![false; ALL_CHORD_INSTRUMENTS.len()];
    let mut seen_lead = vec![false; ALL_LEAD_INSTRUMENTS.len()];
    let mut seen_bass = vec![false; ALL_BASS_INSTRUMENTS.len()];
    let mut seen_kit = vec![false; ALL_DRUM_KITS.len()];
    let mut seen_triplet = false;
    let mut seen_keys_led = false;

    let mut history = TuneHistory::new();
    for seed in 1..=600u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let comp = Composer::new_with_history(seed * 65537 + 17, mood, &mut history);
        let cfg = &comp.config;

        seen_prog[cfg.progression_idx] = true;
        seen_prog[cfg.progression_b_idx] = true;
        seen_groove[cfg.groove_idx] = true;
        seen_hat[cfg.hat_pattern_idx] = true;
        seen_hat[cfg.hat_pattern_a2_idx] = true;
        seen_motif[cfg.motif_a_template] = true;
        seen_motif[cfg.motif_b_template] = true;
        seen_comp[ALL_COMPING_STYLES
            .iter()
            .position(|&c| c == cfg.comping_a)
            .unwrap()] = true;
        seen_comp[ALL_COMPING_STYLES
            .iter()
            .position(|&c| c == cfg.comping_b)
            .unwrap()] = true;
        seen_comp[ALL_COMPING_STYLES
            .iter()
            .position(|&c| c == cfg.comping_a2)
            .unwrap()] = true;
        seen_struct[cfg.structure_idx] = true;
        seen_chord[ALL_CHORD_INSTRUMENTS
            .iter()
            .position(|&c| c == cfg.chord_instrument)
            .unwrap()] = true;
        seen_lead[ALL_LEAD_INSTRUMENTS
            .iter()
            .position(|&c| c == cfg.lead_instrument)
            .unwrap()] = true;
        seen_bass[ALL_BASS_INSTRUMENTS
            .iter()
            .position(|&c| c == cfg.bass_instrument)
            .unwrap()] = true;
        seen_kit[ALL_DRUM_KITS
            .iter()
            .position(|&c| c == cfg.drum_kit.kind)
            .unwrap()] = true;
        if cfg.triplet_feel {
            seen_triplet = true;
        }
        if cfg.keys_led {
            seen_keys_led = true;
        }
    }

    assert!(
        seen_prog.iter().all(|&b| b),
        "unreached progression: {seen_prog:?}"
    );
    assert!(
        seen_groove.iter().all(|&b| b),
        "unreached groove: {seen_groove:?}"
    );
    assert!(
        seen_hat.iter().all(|&b| b),
        "unreached hat pattern: {seen_hat:?}"
    );
    assert!(
        seen_motif.iter().all(|&b| b),
        "unreached motif template: {seen_motif:?}"
    );
    assert!(
        seen_comp.iter().all(|&b| b),
        "unreached comping style: {seen_comp:?}"
    );
    assert!(
        seen_struct.iter().all(|&b| b),
        "unreached structure: {seen_struct:?}"
    );
    assert!(seen_chord.iter().all(|&b| b), "unreached chord instrument");
    assert!(seen_lead.iter().all(|&b| b), "unreached lead instrument");
    assert!(seen_bass.iter().all(|&b| b), "unreached bass instrument");
    assert!(seen_kit.iter().all(|&b| b), "unreached drum kit");
    assert!(seen_triplet, "triplet_feel was never reached");
    assert!(seen_keys_led, "keys_led was never reached");
}

#[test]
fn strong_beat_and_clash_rules_hold_per_beat_including_split_bars_and_no_dropped_events() {
    let mut bar_events = BarEvents::empty();
    let mut split_bars_seen = 0usize;
    let mut split_bar_second_half_notes = 0usize;

    for seed in 1..=35u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let mut comp = Composer::new(seed * 4099, mood, None, None);
        while !comp.is_finished() {
            comp.generate_next_bar(SR, &mut bar_events);
            assert_eq!(
                bar_events.dropped_events, 0,
                "bar event buffer overflowed (dropped={})",
                bar_events.dropped_events
            );
            if bar_events.chord_second.is_some() {
                split_bars_seen += 1;
            }
            for ev in bar_events.events.iter().take(bar_events.len) {
                if ev.kind == EventKind::MelodyNote {
                    let (root, qual) = bar_events.chord_at_step(ev.step);
                    if bar_events.chord_second.is_some() && ev.step >= 8 {
                        split_bar_second_half_notes += 1;
                    }
                    if ev.step.is_multiple_of(4) {
                        assert!(
                            is_chord_tone(ev.midi_note, root, qual),
                            "split/normal strong-beat melody {} not chord tone of ({root}, {qual:?})",
                            ev.midi_note
                        );
                    } else {
                        assert!(
                            is_consonant_over_chord(ev.midi_note, root, qual),
                            "split/normal weak-beat melody {} clashes with ({root}, {qual:?})",
                            ev.midi_note
                        );
                    }
                }
            }
        }
    }

    assert!(
        split_bars_seen >= 20,
        "expected split bars to occur frequently, saw {split_bars_seen}"
    );
    assert!(
        split_bar_second_half_notes >= 10,
        "expected melody notes in second half of split bars, saw {split_bar_second_half_notes}"
    );
}

#[test]
fn every_tune_lasts_between_110_and_250_seconds() {
    let mut history = TuneHistory::new();
    for seed in 1..=120u64 {
        let mood = match seed % 3 {
            0 => Mood::Focus,
            1 => Mood::Chill,
            _ => Mood::Sleepy,
        };
        let comp = Composer::new_with_history(seed * 12347, mood, &mut history);
        let secs = comp.config.duration_secs();
        assert!(
            (110.0..=250.0).contains(&secs),
            "tune duration {secs:.1}s out of [110, 250]s (mood={mood:?}, bpm={}, bars={})",
            comp.config.bpm,
            comp.config.total_bars
        );
    }
}

#[test]
fn each_instrument_and_kit_choice_level_matched_within_4_db() {
    fn measure_rms_db(mut synth: Synth, events: &[NoteEvent], total_samples: usize) -> f64 {
        let mut cursor = 0usize;
        let mut sum_sq = 0.0f64;
        for s in 0..total_samples {
            while cursor < events.len() && events[cursor].sample_offset as usize <= s {
                synth.trigger(&events[cursor]);
                cursor += 1;
            }
            let o = synth.render_sample();
            let l = (o.music_l + o.melody_l + o.drums_l) as f64;
            let r = (o.music_r + o.melody_r + o.drums_r) as f64;
            sum_sq += l * l + r * r;
        }
        let rms = (sum_sq / (total_samples * 2) as f64).sqrt();
        20.0 * rms.max(1e-9).log10()
    }

    let base_comp = Composer::new(42, Mood::Focus, None, None);
    let dur_2s = (SR as usize) * 2;

    // 1. Chord instruments (same 4-note chord strummed)
    let chord_events: Vec<NoteEvent> = [57u8, 60, 64, 67]
        .iter()
        .enumerate()
        .map(|(i, &m)| NoteEvent {
            sample_offset: (i as u32) * 320,
            kind: EventKind::KeysNote,
            midi_note: m,
            velocity: 0.55,
            duration_samples: SR + SR / 2,
            step: 0,
        })
        .collect();
    let mut chord_dbs = Vec::new();
    for &inst in &ALL_CHORD_INSTRUMENTS {
        let mut cfg = base_comp.config;
        cfg.chord_instrument = inst;
        let mut synth = Synth::new(SR, 1);
        synth.apply_tune(&cfg);
        chord_dbs.push(measure_rms_db(synth, &chord_events, dur_2s));
    }
    let chord_spread = chord_dbs.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - chord_dbs.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        chord_spread <= 4.0,
        "chord instruments RMS spread {chord_spread:.2} dB > 4 dB: {chord_dbs:?}"
    );

    // 2. Lead instruments (same 3-note melodic phrase)
    let lead_events = vec![
        NoteEvent {
            sample_offset: 0,
            kind: EventKind::MelodyNote,
            midi_note: 76,
            velocity: 0.58,
            duration_samples: SR / 2,
            step: 0,
        },
        NoteEvent {
            sample_offset: SR * 3 / 4,
            kind: EventKind::MelodyNote,
            midi_note: 79,
            velocity: 0.56,
            duration_samples: SR / 2,
            step: 6,
        },
        NoteEvent {
            sample_offset: SR * 5 / 4,
            kind: EventKind::MelodyNote,
            midi_note: 74,
            velocity: 0.54,
            duration_samples: SR / 2,
            step: 10,
        },
    ];
    let mut lead_dbs = Vec::new();
    for &inst in &ALL_LEAD_INSTRUMENTS {
        let mut cfg = base_comp.config;
        cfg.lead_instrument = inst;
        let mut synth = Synth::new(SR, 1);
        synth.apply_tune(&cfg);
        lead_dbs.push(measure_rms_db(synth, &lead_events, dur_2s));
    }
    let lead_spread = lead_dbs.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - lead_dbs.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        lead_spread <= 4.0,
        "lead instruments RMS spread {lead_spread:.2} dB > 4 dB: {lead_dbs:?}"
    );

    // 3. Bass instruments (same 2-note bass bar)
    let bass_events = vec![
        NoteEvent {
            sample_offset: 0,
            kind: EventKind::BassNote,
            midi_note: 38,
            velocity: 0.68,
            duration_samples: SR,
            step: 0,
        },
        NoteEvent {
            sample_offset: SR,
            kind: EventKind::BassNote,
            midi_note: 45,
            velocity: 0.62,
            duration_samples: SR * 3 / 4,
            step: 8,
        },
    ];
    let mut bass_dbs = Vec::new();
    for &inst in &ALL_BASS_INSTRUMENTS {
        let mut cfg = base_comp.config;
        cfg.bass_instrument = inst;
        let mut synth = Synth::new(SR, 1);
        synth.apply_tune(&cfg);
        bass_dbs.push(measure_rms_db(synth, &bass_events, dur_2s));
    }
    let bass_spread = bass_dbs.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - bass_dbs.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        bass_spread <= 4.0,
        "bass instruments RMS spread {bass_spread:.2} dB > 4 dB: {bass_dbs:?}"
    );

    // 4. Drum kits (same 1-bar groove)
    let drum_events = vec![
        NoteEvent {
            sample_offset: 0,
            kind: EventKind::Kick,
            midi_note: 36,
            velocity: 0.88,
            duration_samples: SR / 4,
            step: 0,
        },
        NoteEvent {
            sample_offset: SR / 4,
            kind: EventKind::ClosedHat,
            midi_note: 42,
            velocity: 0.55,
            duration_samples: SR / 20,
            step: 2,
        },
        NoteEvent {
            sample_offset: SR / 2,
            kind: EventKind::Snare,
            midi_note: 38,
            velocity: 0.85,
            duration_samples: SR / 5,
            step: 4,
        },
        NoteEvent {
            sample_offset: SR * 3 / 4,
            kind: EventKind::ClosedHat,
            midi_note: 42,
            velocity: 0.55,
            duration_samples: SR / 20,
            step: 6,
        },
        NoteEvent {
            sample_offset: SR,
            kind: EventKind::Kick,
            midi_note: 36,
            velocity: 0.80,
            duration_samples: SR / 4,
            step: 8,
        },
        NoteEvent {
            sample_offset: SR * 3 / 2,
            kind: EventKind::Snare,
            midi_note: 38,
            velocity: 0.85,
            duration_samples: SR / 5,
            step: 12,
        },
    ];
    let mut kit_dbs = Vec::new();
    for &kit_kind in &ALL_DRUM_KITS {
        let mut cfg = base_comp.config;
        cfg.drum_kit.kind = kit_kind;
        cfg.drum_kit.snare_rim_blend = match kit_kind {
            super::composer::DrumKitKind::DustyBoomBap => 0.30,
            super::composer::DrumKitKind::WoodyRim => 0.78,
            super::composer::DrumKitKind::MellowBrush => 0.15,
        };
        let mut synth = Synth::new(SR, 1);
        synth.apply_tune(&cfg);
        kit_dbs.push(measure_rms_db(synth, &drum_events, dur_2s));
    }
    let kit_spread = kit_dbs.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - kit_dbs.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        kit_spread <= 4.0,
        "drum kits RMS spread {kit_spread:.2} dB > 4 dB: {kit_dbs:?}"
    );
}

#[test]
fn five_minutes_across_tune_changes_drops_no_events() {
    let mut eng = Engine::new(12345, SR);
    eng.set_rain(true);
    eng.set_crackle(true);

    let mut buf = vec![0.0f32; 4096 * 2];
    let total_chunks = (SR as usize * 300) / 4096;
    for i in 0..total_chunks {
        if i == 50 || i == 150 {
            eng.next_tune();
        }
        eng.render(&mut buf);
    }

    assert!(
        eng.tune_index() >= 2,
        "expected multiple tune transitions during render (tune_index={})",
        eng.tune_index()
    );
    assert_eq!(eng.dropped_events(), 0, "no bar events should be dropped during render");
}
