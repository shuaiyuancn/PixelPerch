/// Musical mood controlling tempo, density, filter brightness, and drum intensity.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mood {
    Focus,
    Chill,
    Sleepy,
}

impl Mood {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Mood::Chill,
            2 => Mood::Sleepy,
            _ => Mood::Focus,
        }
    }

    pub fn to_u32(self) -> u32 {
        match self {
            Mood::Focus => 0,
            Mood::Chill => 1,
            Mood::Sleepy => 2,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChordQuality {
    Maj7,
    Maj9,
    Min7,
    Min9,
    Min11,
    Dom7,
    Dom9,
    Dom13,
    Dom7b9,
    HalfDim7,
    Dim7,
    Sus4Dom9,
}

pub const ALL_QUALITIES: [ChordQuality; 12] = [
    ChordQuality::Maj7,
    ChordQuality::Maj9,
    ChordQuality::Min7,
    ChordQuality::Min9,
    ChordQuality::Min11,
    ChordQuality::Dom7,
    ChordQuality::Dom9,
    ChordQuality::Dom13,
    ChordQuality::Dom7b9,
    ChordQuality::HalfDim7,
    ChordQuality::Dim7,
    ChordQuality::Sus4Dom9,
];

#[derive(Copy, Clone, Debug)]
pub struct ChordSpec {
    /// Semitone offset from the tune's tonic (0..12).
    pub root_offset: u8,
    pub quality: ChordQuality,
}

#[derive(Copy, Clone, Debug)]
pub struct Progression {
    pub name: &'static str,
    pub is_minor: bool,
    pub chords: &'static [ChordSpec],
}

const fn c(root_offset: u8, quality: ChordQuality) -> ChordSpec {
    ChordSpec {
        root_offset,
        quality,
    }
}

/// 40 idiomatic 4- and 8-bar lofi and jazz progressions (25 major, 15 minor; 10 of 8 bars).
pub const PROGRESSIONS: &[Progression] = &[
    // --- Major 4-bar progressions (1..20) ---
    // 1. Classic ii-V-I-vi
    Progression {
        name: "ii-V-I-vi",
        is_minor: false,
        chords: &[
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
            c(0, ChordQuality::Maj9),
            c(9, ChordQuality::Min9),
        ],
    },
    // 2. iii-vi-ii-V turnaround
    Progression {
        name: "iii-vi-ii-V",
        is_minor: false,
        chords: &[
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Min9),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
        ],
    },
    // 3. Lofi IVmaj7-iii7-vi7-ii9
    Progression {
        name: "IV-iii-vi-ii",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Min9),
            c(2, ChordQuality::Min9),
        ],
    },
    // 4. Borrowed minor iv: IVmaj9-iv9-iii7-vi9
    Progression {
        name: "IV-iv-iii-vi",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(5, ChordQuality::Min9),
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Min9),
        ],
    },
    // 5. Tritone substitution turnaround: ii9-bII9-Imaj9-VI7b9
    Progression {
        name: "tritone-sub",
        is_minor: false,
        chords: &[
            c(2, ChordQuality::Min9),
            c(1, ChordQuality::Dom9),
            c(0, ChordQuality::Maj9),
            c(9, ChordQuality::Dom7b9),
        ],
    },
    // 6. Nostalgic I-V9sus-vi-IV
    Progression {
        name: "I-Vsus-vi-IV",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(7, ChordQuality::Sus4Dom9),
            c(9, ChordQuality::Min9),
            c(5, ChordQuality::Maj9),
        ],
    },
    // 7. Dreamy IV-I-ii11-V9sus
    Progression {
        name: "IV-I-ii11-Vsus",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(0, ChordQuality::Maj9),
            c(2, ChordQuality::Min11),
            c(7, ChordQuality::Sus4Dom9),
        ],
    },
    // 8. Floating IV-Vsus-iii-vi
    Progression {
        name: "floating-IV-Vsus-iii-vi",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(7, ChordQuality::Sus4Dom9),
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Min9),
        ],
    },
    // 9. Warm I-vi-ii-V
    Progression {
        name: "I-vi-ii-V",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(9, ChordQuality::Min9),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
        ],
    },
    // 10. Neo-soul vi-IV-I-V
    Progression {
        name: "vi-IV-I-Vsus",
        is_minor: false,
        chords: &[
            c(9, ChordQuality::Min9),
            c(5, ChordQuality::Maj9),
            c(0, ChordQuality::Maj9),
            c(7, ChordQuality::Sus4Dom9),
        ],
    },
    // 11. Chromatic walkdown I-III7-vi-iv9
    Progression {
        name: "I-III7-vi-iv",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(4, ChordQuality::Dom7b9),
            c(9, ChordQuality::Min9),
            c(5, ChordQuality::Min9),
        ],
    },
    // 12. Sunny I-IV-iii-ii
    Progression {
        name: "I-IV-iii-ii",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(5, ChordQuality::Maj9),
            c(4, ChordQuality::Min7),
            c(2, ChordQuality::Min11),
        ],
    },
    // 13. Backdoor cadence IV-bVII13-I-vi
    Progression {
        name: "backdoor-IV-bVII-I-vi",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(10, ChordQuality::Dom13),
            c(0, ChordQuality::Maj9),
            c(9, ChordQuality::Min9),
        ],
    },
    // 14. Secondary dominant I-VI7-ii9-V13
    Progression {
        name: "I-VI7-ii-V",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj7),
            c(9, ChordQuality::Dom7b9),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
        ],
    },
    // 15. Lydian drift I-II9-ii9-V13
    Progression {
        name: "I-II9-ii9-V13",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(2, ChordQuality::Dom9),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
        ],
    },
    // 16. vi-ii-V-I jazz loop
    Progression {
        name: "vi-ii-V-I",
        is_minor: false,
        chords: &[
            c(9, ChordQuality::Min11),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom9),
            c(0, ChordQuality::Maj9),
        ],
    },
    // 17. Modal ii11-iii7-IVmaj9-iii7
    Progression {
        name: "ii-iii-IV-iii",
        is_minor: false,
        chords: &[
            c(2, ChordQuality::Min11),
            c(4, ChordQuality::Min7),
            c(5, ChordQuality::Maj9),
            c(4, ChordQuality::Min7),
        ],
    },
    // 18. Bittersweet iii-bIII°7-ii9-V13
    Progression {
        name: "iii-dim-ii-V",
        is_minor: false,
        chords: &[
            c(4, ChordQuality::Min7),
            c(3, ChordQuality::Dim7),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
        ],
    },
    // 19. Warm IV-V13-I-bVII9
    Progression {
        name: "IV-V-I-bVII",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(7, ChordQuality::Dom13),
            c(0, ChordQuality::Maj9),
            c(10, ChordQuality::Dom9),
        ],
    },
    // 20. Quiet vi-iii-IV-I
    Progression {
        name: "vi-iii-IV-I",
        is_minor: false,
        chords: &[
            c(9, ChordQuality::Min9),
            c(4, ChordQuality::Min7),
            c(5, ChordQuality::Maj9),
            c(0, ChordQuality::Maj9),
        ],
    },
    // --- Major 8-bar progressions (21..25) ---
    // 21. Neo-soul 8-bar with borrowed iv
    Progression {
        name: "neo-soul-8",
        is_minor: false,
        chords: &[
            c(5, ChordQuality::Maj9),
            c(4, ChordQuality::Min7),
            c(2, ChordQuality::Min9),
            c(0, ChordQuality::Maj9),
            c(5, ChordQuality::Maj9),
            c(5, ChordQuality::Min9),
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Dom7b9),
        ],
    },
    // 22. Rainy jazz 8-bar with tritone sub
    Progression {
        name: "rainy-jazz-8",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(9, ChordQuality::Dom7b9),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Dom7b9),
            c(2, ChordQuality::Min9),
            c(1, ChordQuality::Dom9),
        ],
    },
    // 23. Misty-style 8-bar major
    Progression {
        name: "misty-8",
        is_minor: false,
        chords: &[
            c(0, ChordQuality::Maj9),
            c(7, ChordQuality::Min9),
            c(0, ChordQuality::Dom13),
            c(5, ChordQuality::Maj9),
            c(5, ChordQuality::Min9),
            c(10, ChordQuality::Dom13),
            c(0, ChordQuality::Maj9),
            c(9, ChordQuality::Min9),
        ],
    },
    // 24. Cafe walk 8-bar starting on ii
    Progression {
        name: "cafe-walk-8",
        is_minor: false,
        chords: &[
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
            c(4, ChordQuality::Min7),
            c(9, ChordQuality::Min9),
            c(2, ChordQuality::Min11),
            c(5, ChordQuality::Min9),
            c(0, ChordQuality::Maj9),
            c(7, ChordQuality::Sus4Dom9),
        ],
    },
    // 25. Evening terrace 8-bar starting on vi
    Progression {
        name: "terrace-8",
        is_minor: false,
        chords: &[
            c(9, ChordQuality::Min9),
            c(2, ChordQuality::Min9),
            c(7, ChordQuality::Dom13),
            c(0, ChordQuality::Maj9),
            c(5, ChordQuality::Maj9),
            c(4, ChordQuality::Dom7b9),
            c(9, ChordQuality::Min11),
            c(7, ChordQuality::Sus4Dom9),
        ],
    },
    // --- Minor 4-bar progressions (26..35) ---
    // 26. Minor lofi i-VI-III-VII
    Progression {
        name: "minor-i-VI-III-VII",
        is_minor: true,
        chords: &[
            c(0, ChordQuality::Min9),
            c(8, ChordQuality::Maj9),
            c(3, ChordQuality::Maj7),
            c(10, ChordQuality::Dom13),
        ],
    },
    // 27. Minor ii-V-i-VI
    Progression {
        name: "minor-ii-V-i-VI",
        is_minor: true,
        chords: &[
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min9),
            c(8, ChordQuality::Maj9),
        ],
    },
    // 28. Minor i-iv-VII-III
    Progression {
        name: "minor-i-iv-VII-III",
        is_minor: true,
        chords: &[
            c(0, ChordQuality::Min11),
            c(5, ChordQuality::Min9),
            c(10, ChordQuality::Dom13),
            c(3, ChordQuality::Maj9),
        ],
    },
    // 29. Minor Andalusian jazz: i9-VII13-VImaj9-V7b9
    Progression {
        name: "minor-descending",
        is_minor: true,
        chords: &[
            c(0, ChordQuality::Min9),
            c(10, ChordQuality::Dom13),
            c(8, ChordQuality::Maj9),
            c(7, ChordQuality::Dom7b9),
        ],
    },
    // 30. Dorian groove i9-IV13-i9-bVII9
    Progression {
        name: "dorian-i-IV",
        is_minor: true,
        chords: &[
            c(0, ChordQuality::Min9),
            c(5, ChordQuality::Dom13),
            c(0, ChordQuality::Min11),
            c(10, ChordQuality::Dom9),
        ],
    },
    // 31. Minor VI-VII-i-v
    Progression {
        name: "minor-VI-VII-i-v",
        is_minor: true,
        chords: &[
            c(8, ChordQuality::Maj9),
            c(10, ChordQuality::Dom9),
            c(0, ChordQuality::Min9),
            c(7, ChordQuality::Min7),
        ],
    },
    // 32. Minor iv-i-iiø-V7b9
    Progression {
        name: "minor-iv-i-ii-V",
        is_minor: true,
        chords: &[
            c(5, ChordQuality::Min9),
            c(0, ChordQuality::Min9),
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
        ],
    },
    // 33. Minor III-VI-iiø-V7b9
    Progression {
        name: "minor-III-VI-ii-V",
        is_minor: true,
        chords: &[
            c(3, ChordQuality::Maj9),
            c(8, ChordQuality::Maj9),
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
        ],
    },
    // 34. Minor tritone sub iv9-bII9-i9-V9sus
    Progression {
        name: "minor-tritone",
        is_minor: true,
        chords: &[
            c(5, ChordQuality::Min9),
            c(1, ChordQuality::Dom9),
            c(0, ChordQuality::Min9),
            c(7, ChordQuality::Sus4Dom9),
        ],
    },
    // 35. Minor misty VII-III-VI-V7b9
    Progression {
        name: "minor-VII-III-VI-V",
        is_minor: true,
        chords: &[
            c(10, ChordQuality::Dom13),
            c(3, ChordQuality::Maj9),
            c(8, ChordQuality::Maj9),
            c(7, ChordQuality::Dom7b9),
        ],
    },
    // --- Minor 8-bar progressions (36..40) ---
    // 36. Autumn-leaves 8-bar
    Progression {
        name: "autumn-8",
        is_minor: true,
        chords: &[
            c(5, ChordQuality::Min9),
            c(10, ChordQuality::Dom13),
            c(3, ChordQuality::Maj9),
            c(8, ChordQuality::Maj9),
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min9),
            c(0, ChordQuality::Min11),
        ],
    },
    // 37. Midnight blue 8-bar minor
    Progression {
        name: "midnight-blue-8",
        is_minor: true,
        chords: &[
            c(0, ChordQuality::Min9),
            c(0, ChordQuality::Min11),
            c(5, ChordQuality::Min9),
            c(5, ChordQuality::Dom13),
            c(8, ChordQuality::Maj9),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min9),
            c(2, ChordQuality::HalfDim7),
        ],
    },
    // 38. Velvet rain 8-bar starting on VI
    Progression {
        name: "velvet-rain-8",
        is_minor: true,
        chords: &[
            c(8, ChordQuality::Maj9),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min9),
            c(10, ChordQuality::Dom13),
            c(5, ChordQuality::Min9),
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min11),
        ],
    },
    // 39. Night train 8-bar starting on iv
    Progression {
        name: "night-train-8",
        is_minor: true,
        chords: &[
            c(5, ChordQuality::Min9),
            c(0, ChordQuality::Min9),
            c(8, ChordQuality::Maj9),
            c(3, ChordQuality::Maj7),
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min9),
            c(1, ChordQuality::Dom9),
        ],
    },
    // 40. Blue room 8-bar starting on iiø
    Progression {
        name: "blue-room-8",
        is_minor: true,
        chords: &[
            c(2, ChordQuality::HalfDim7),
            c(7, ChordQuality::Dom7b9),
            c(0, ChordQuality::Min9),
            c(5, ChordQuality::Min9),
            c(10, ChordQuality::Dom13),
            c(3, ChordQuality::Maj9),
            c(8, ChordQuality::Maj9),
            c(7, ChordQuality::Dom7b9),
        ],
    },
];

/// Returns an idiomatic substituted extension for harmonic color on repeats.
pub fn substitute_extension(q: ChordQuality) -> ChordQuality {
    match q {
        ChordQuality::Maj7 => ChordQuality::Maj9,
        ChordQuality::Maj9 => ChordQuality::Maj7,
        ChordQuality::Min7 => ChordQuality::Min9,
        ChordQuality::Min9 => ChordQuality::Min11,
        ChordQuality::Min11 => ChordQuality::Min9,
        ChordQuality::Dom7 => ChordQuality::Dom9,
        ChordQuality::Dom9 => ChordQuality::Dom13,
        ChordQuality::Dom13 => ChordQuality::Dom9,
        ChordQuality::Dom7b9 => ChordQuality::Dom13,
        ChordQuality::Sus4Dom9 => ChordQuality::Dom13,
        other => other,
    }
}

/// Builds a passing/approach chord leading into `next_root_pc`:
/// 0 = secondary dominant (V9 of next), 1 = tritone substitute (bII9 of next),
/// 2 = diminished passing chord (vii°7 of next).
pub fn passing_chord_into(next_root_pc: u8, variant: usize) -> (u8, ChordQuality) {
    match variant % 3 {
        0 => ((next_root_pc + 7) % 12, ChordQuality::Dom9),
        1 => ((next_root_pc + 1) % 12, ChordQuality::Dom9),
        _ => ((next_root_pc + 11) % 12, ChordQuality::Dim7),
    }
}

/// Rootless (or near-rootless) 4-note pitch-class intervals for each chord quality.
fn voicing_pcs(quality: ChordQuality) -> [u8; 4] {
    match quality {
        ChordQuality::Maj7 | ChordQuality::Maj9 => [4, 7, 11, 2], // 3, 5, 7, 9
        ChordQuality::Min7 => [3, 7, 10, 0],                      // b3, 5, b7, 1
        ChordQuality::Min9 => [3, 7, 10, 2],                      // b3, 5, b7, 9
        ChordQuality::Min11 => [3, 5, 10, 2],                     // b3, 11, b7, 9
        ChordQuality::Dom7 | ChordQuality::Dom9 => [4, 7, 10, 2], // 3, 5, b7, 9
        ChordQuality::Dom13 => [4, 9, 10, 2],                     // 3, 13, b7, 9
        ChordQuality::Dom7b9 => [4, 7, 10, 1],                    // 3, 5, b7, b9
        ChordQuality::HalfDim7 => [3, 6, 10, 0],                  // b3, b5, b7, 1
        ChordQuality::Dim7 => [0, 3, 6, 9],                       // 1, b3, b5, bb7
        ChordQuality::Sus4Dom9 => [5, 7, 10, 2],                  // 4, 5, b7, 9
    }
}

/// Returns chord-tone pitch classes (0..12) for melody targeting.
pub fn chord_tone_pcs(root_pc: u8, quality: ChordQuality) -> ([u8; 5], usize) {
    let intervals: &[u8] = match quality {
        ChordQuality::Maj7 => &[0, 4, 7, 11],
        ChordQuality::Maj9 => &[0, 4, 7, 11, 2],
        ChordQuality::Min7 => &[0, 3, 7, 10],
        ChordQuality::Min9 => &[0, 3, 7, 10, 2],
        ChordQuality::Min11 => &[0, 3, 5, 10, 2],
        ChordQuality::Dom7 => &[0, 4, 7, 10],
        ChordQuality::Dom9 => &[0, 4, 7, 10, 2],
        ChordQuality::Dom13 => &[0, 4, 9, 10, 2],
        ChordQuality::Dom7b9 => &[0, 4, 7, 10, 1],
        ChordQuality::HalfDim7 => &[0, 3, 6, 10],
        ChordQuality::Dim7 => &[0, 3, 6, 9],
        ChordQuality::Sus4Dom9 => &[0, 5, 7, 10, 2],
    };
    let mut out = [0u8; 5];
    for (i, &iv) in intervals.iter().enumerate() {
        out[i] = (root_pc + iv) % 12;
    }
    (out, intervals.len())
}

pub fn is_chord_tone(midi: u8, root_pc: u8, quality: ChordQuality) -> bool {
    let pc = midi % 12;
    let (tones, len) = chord_tone_pcs(root_pc, quality);
    tones[..len].contains(&pc)
}

/// Returns true if `midi` is either a chord tone of `(root_pc, quality)` or not
/// a semitone (mod 12) away from any chord tone.
pub fn is_consonant_over_chord(midi: u8, root_pc: u8, quality: ChordQuality) -> bool {
    let pc = midi % 12;
    let (tones, len) = chord_tone_pcs(root_pc, quality);
    if tones[..len].contains(&pc) {
        return true;
    }
    for &ct in &tones[..len] {
        let diff = (pc + 12 - ct) % 12;
        if diff == 1 || diff == 11 {
            return false;
        }
    }
    true
}

pub fn scale_pcs(key_pc: u8, is_minor: bool) -> [u8; 7] {
    let intervals = if is_minor {
        [0, 2, 3, 5, 7, 8, 10] // Natural minor
    } else {
        [0, 2, 4, 5, 7, 9, 11] // Major
    };
    let mut out = [0u8; 7];
    for i in 0..7 {
        out[i] = (key_pc + intervals[i]) % 12;
    }
    out
}

pub fn pentatonic_pcs(key_pc: u8, is_minor: bool) -> [u8; 5] {
    let intervals = if is_minor {
        [0, 3, 5, 7, 10] // Minor pentatonic
    } else {
        [0, 2, 4, 7, 9] // Major pentatonic
    };
    let mut out = [0u8; 5];
    for i in 0..5 {
        out[i] = (key_pc + intervals[i]) % 12;
    }
    out
}

/// Finds the nearest MIDI note in `[lo, hi]` that is a chord tone of `(root_pc, quality)`.
pub fn nearest_chord_tone(
    target_midi: i32,
    root_pc: u8,
    quality: ChordQuality,
    lo: u8,
    hi: u8,
) -> u8 {
    let mut best = lo;
    let mut best_dist = i32::MAX;
    for m in lo..=hi {
        if is_chord_tone(m, root_pc, quality) {
            let d = (m as i32 - target_midi).abs();
            if d < best_dist {
                best_dist = d;
                best = m;
            }
        }
    }
    best
}

/// Finds the nearest MIDI note in `[lo, hi]` belonging to the scale (or pentatonic).
pub fn nearest_scale_tone(
    target_midi: i32,
    key_pc: u8,
    is_minor: bool,
    pentatonic: bool,
    lo: u8,
    hi: u8,
) -> u8 {
    let mut best = lo;
    let mut best_dist = i32::MAX;
    let scale = scale_pcs(key_pc, is_minor);
    let penta = pentatonic_pcs(key_pc, is_minor);
    for m in lo..=hi {
        let pc = m % 12;
        let in_set = if pentatonic {
            penta.contains(&pc)
        } else {
            scale.contains(&pc)
        };
        if in_set {
            let d = (m as i32 - target_midi).abs();
            if d < best_dist {
                best_dist = d;
                best = m;
            }
        }
    }
    best
}

pub const VOICING_MIN_MIDI: u8 = 52;
pub const VOICING_MAX_MIDI: u8 = 76;

/// Checks voicing hygiene: in [52, 76], strictly ascending, no muddy low clusters,
/// and no minor ninth (13 semitones) between any pair of voices unless `Dom7b9`.
pub fn is_valid_voicing(notes: &[u8; 4], quality: ChordQuality) -> bool {
    for i in 0..4 {
        if notes[i] < VOICING_MIN_MIDI || notes[i] > VOICING_MAX_MIDI {
            return false;
        }
        if i > 0 && notes[i] <= notes[i - 1] {
            return false;
        }
    }
    // Span limit keeps voicing cohesive.
    if notes[3] - notes[0] > 20 {
        return false;
    }
    // Avoid low muddy clusters: below MIDI 60 require at least 3 semitones between adjacent notes;
    // below MIDI 64 forbid 1-semitone clusters.
    for i in 0..3 {
        let gap = notes[i + 1] - notes[i];
        if notes[i] < 60 && gap < 3 {
            return false;
        }
        if notes[i] < 64 && gap < 2 {
            return false;
        }
    }
    // Forbid minor ninths (13 semitones) between any pair of voices unless Dom7b9.
    if quality != ChordQuality::Dom7b9 {
        for i in 0..4 {
            for j in (i + 1)..4 {
                if notes[j] - notes[i] == 13 {
                    return false;
                }
            }
        }
    }
    true
}

/// Builds a rootless 4-note chord voicing in MIDI 52..=76 with smooth voice leading
/// from `prev_voicing`.
pub fn voice_chord(root_pc: u8, quality: ChordQuality, prev_voicing: Option<&[u8; 4]>) -> [u8; 4] {
    voice_chord_with_bias(root_pc, quality, prev_voicing, 0)
}

/// Builds a rootless 4-note chord voicing in MIDI 52..=76 with optional `register_bias`
/// (in semitones, e.g. -4..=+4) to vary inversions/register across repeats.
pub fn voice_chord_with_bias(
    root_pc: u8,
    quality: ChordQuality,
    prev_voicing: Option<&[u8; 4]>,
    register_bias: i32,
) -> [u8; 4] {
    let raw_pcs = voicing_pcs(quality);
    let mut pcs = [0u8; 4];
    for i in 0..4 {
        pcs[i] = (root_pc + raw_pcs[i]) % 12;
    }
    pcs.sort_unstable();

    let mut best: Option<[u8; 4]> = None;
    let mut best_cost = i32::MAX;

    // Try all 4 inversions, both close and drop-2, across octave transpositions.
    for inv in 0..4 {
        for base_oct in 3..=5i32 {
            let mut close = [0i32; 4];
            let mut cur = base_oct * 12 + pcs[inv] as i32;
            close[0] = cur;
            for k in 1..4 {
                let pc = pcs[(inv + k) % 4] as i32;
                let mut next = (cur / 12) * 12 + pc;
                while next <= cur {
                    next += 12;
                }
                close[k] = next;
                cur = next;
            }

            // Candidate 1: close position
            consider_candidate(
                &close,
                quality,
                prev_voicing,
                register_bias,
                &mut best,
                &mut best_cost,
            );

            // Candidate 2: drop-2 (drop the second-highest note down an octave)
            let mut drop2 = [close[2] - 12, close[0], close[1], close[3]];
            drop2.sort_unstable();
            consider_candidate(
                &drop2,
                quality,
                prev_voicing,
                register_bias,
                &mut best,
                &mut best_cost,
            );
        }
    }

    best.unwrap_or_else(|| {
        let mut fallback = [52 + pcs[0], 52 + pcs[1], 52 + pcs[2], 52 + pcs[3]];
        fallback.sort_unstable();
        fallback
    })
}

fn consider_candidate(
    cand_i32: &[i32; 4],
    quality: ChordQuality,
    prev_voicing: Option<&[u8; 4]>,
    register_bias: i32,
    best: &mut Option<[u8; 4]>,
    best_cost: &mut i32,
) {
    if cand_i32[0] < VOICING_MIN_MIDI as i32 || cand_i32[3] > VOICING_MAX_MIDI as i32 {
        return;
    }
    let cand = [
        cand_i32[0] as u8,
        cand_i32[1] as u8,
        cand_i32[2] as u8,
        cand_i32[3] as u8,
    ];
    if !is_valid_voicing(&cand, quality) {
        return;
    }

    let target_center = 64 + register_bias;
    let mean = (cand[0] as i32 + cand[1] as i32 + cand[2] as i32 + cand[3] as i32) / 4;

    let cost = if let Some(prev) = prev_voicing {
        let mut movement = 0i32;
        for i in 0..4 {
            movement += (cand[i] as i32 - prev[i] as i32 - register_bias / 2).abs() * 4;
        }
        let top_jump = (cand[3] as i32 - prev[3] as i32).abs();
        if top_jump > 6 {
            movement += (top_jump - 6) * 3;
        }
        movement += (mean - target_center).abs() * 2;
        movement
    } else {
        (mean - target_center).abs() * 4 + (cand[3] as i32 - cand[0] as i32)
    };

    if cost < *best_cost {
        *best_cost = cost;
        *best = Some(cand);
    }
}

/// Bass root in MIDI 33..=44 (A1..G#2), leaving room for fifths, octaves, and approach notes in 31..=50.
pub fn bass_root_midi(root_pc: u8) -> u8 {
    let pc = root_pc % 12;
    let m = 36 + pc; // C2 (36) .. B2 (47)
    if m > 44 {
        m - 12 // A1 (33) .. G#2 (44)
    } else {
        m
    }
}

/// Converts a MIDI note number to frequency in Hz (A4 = 69 = 440 Hz).
#[inline]
pub fn midi_to_hz(midi: f32) -> f32 {
    440.0 * 2.0_f32.powf((midi - 69.0) * (1.0 / 12.0))
}
