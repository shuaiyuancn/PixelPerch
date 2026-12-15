/// Instrument, groove, hat, comping, motif, and structure pools for `Composer`.

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChordInstrument {
    EPiano,
    FeltPiano,
    NylonGuitar,
    WarmOrgan,
}

pub const ALL_CHORD_INSTRUMENTS: [ChordInstrument; 4] = [
    ChordInstrument::EPiano,
    ChordInstrument::FeltPiano,
    ChordInstrument::NylonGuitar,
    ChordInstrument::WarmOrgan,
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LeadInstrument {
    EPiano,
    VibesPluck,
    FluteLead,
    MutedTrumpet,
    KalimbaBell,
    JazzGuitar,
}

pub const ALL_LEAD_INSTRUMENTS: [LeadInstrument; 6] = [
    LeadInstrument::EPiano,
    LeadInstrument::VibesPluck,
    LeadInstrument::FluteLead,
    LeadInstrument::MutedTrumpet,
    LeadInstrument::KalimbaBell,
    LeadInstrument::JazzGuitar,
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BassInstrument {
    RoundSub,
    UprightPluck,
    SoftElectric,
}

pub const ALL_BASS_INSTRUMENTS: [BassInstrument; 3] = [
    BassInstrument::RoundSub,
    BassInstrument::UprightPluck,
    BassInstrument::SoftElectric,
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DrumKitKind {
    DustyBoomBap,
    WoodyRim,
    MellowBrush,
}

pub const ALL_DRUM_KITS: [DrumKitKind; 3] = [
    DrumKitKind::DustyBoomBap,
    DrumKitKind::WoodyRim,
    DrumKitKind::MellowBrush,
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CompingStyle {
    Held,
    Charleston,
    OffbeatStabs,
    Arpeggiated,
    HalfBar,
    Anticipated,
    Rolled,
    SyncopatedNeoSoul,
}

pub const ALL_COMPING_STYLES: [CompingStyle; 8] = [
    CompingStyle::Held,
    CompingStyle::Charleston,
    CompingStyle::OffbeatStabs,
    CompingStyle::Arpeggiated,
    CompingStyle::HalfBar,
    CompingStyle::Anticipated,
    CompingStyle::Rolled,
    CompingStyle::SyncopatedNeoSoul,
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum A2Development {
    Ornamented,
    Inverted,
    Displaced,
    NewEnding,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Intro,
    DrumIntro,
    A,
    B,
    Breakdown,
    A2,
    B2,
    Outro,
}

#[derive(Copy, Clone, Debug)]
pub struct SectionSpec {
    pub kind: SectionKind,
    pub bars: u16,
    /// Optional semitone key lift for this section (e.g. +2 on final A2).
    pub key_shift: u8,
}

pub const MAX_SECTIONS: usize = 7;

#[derive(Copy, Clone, Debug)]
pub struct SongStructure {
    pub name: &'static str,
    pub sections: &'static [SectionSpec],
}

const fn sec(kind: SectionKind, bars: u16) -> SectionSpec {
    SectionSpec {
        kind,
        bars,
        key_shift: 0,
    }
}

const fn sec_lift(kind: SectionKind, bars: u16, key_shift: u8) -> SectionSpec {
    SectionSpec {
        kind,
        bars,
        key_shift,
    }
}

/// 8 distinct song structures with varied openings, breakdowns, B returns, and key lifts.
pub const STRUCTURES: &[SongStructure] = &[
    // 0. Classic Intro-A-B-Breakdown-A2-Outro
    SongStructure {
        name: "classic",
        sections: &[
            sec(SectionKind::Intro, 4),
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 4),
            sec(SectionKind::A2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
    // 1. No intro: starts straight into A groove, includes B2
    SongStructure {
        name: "no-intro-b2",
        sections: &[
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 8),
            sec(SectionKind::A2, 8),
            sec(SectionKind::B2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
    // 2. Drums-first intro
    SongStructure {
        name: "drum-intro",
        sections: &[
            sec(SectionKind::DrumIntro, 4),
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 4),
            sec(SectionKind::A2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
    // 3. Two B sections (ABAB form)
    SongStructure {
        name: "two-b-sections",
        sections: &[
            sec(SectionKind::Intro, 4),
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::A2, 8),
            sec(SectionKind::B2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
    // 4. Key-change lift (+2 semitones) on final A2 and Outro
    SongStructure {
        name: "key-lift",
        sections: &[
            sec(SectionKind::Intro, 4),
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 4),
            sec_lift(SectionKind::A2, 8, 2),
            sec_lift(SectionKind::Outro, 4, 2),
        ],
    },
    // 5. Long dreamy breakdown (8 bars)
    SongStructure {
        name: "long-breakdown",
        sections: &[
            sec(SectionKind::Intro, 4),
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 8),
            sec(SectionKind::A2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
    // 6. Slow-bloom 8-bar intro
    SongStructure {
        name: "long-intro",
        sections: &[
            sec(SectionKind::Intro, 8),
            sec(SectionKind::A, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 4),
            sec(SectionKind::A2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
    // 7. Double-A build before B
    SongStructure {
        name: "double-a",
        sections: &[
            sec(SectionKind::Intro, 4),
            sec(SectionKind::A, 8),
            sec(SectionKind::A2, 8),
            sec(SectionKind::B, 8),
            sec(SectionKind::Breakdown, 4),
            sec(SectionKind::A2, 8),
            sec(SectionKind::Outro, 4),
        ],
    },
];

/// Kick & snare groove template (16 sixteenth-note probabilities/weights).
#[derive(Copy, Clone, Debug)]
pub struct DrumGroove {
    pub name: &'static str,
    pub kick: [f32; 16],
    pub snare: [f32; 16],
}

/// 12 idiomatic lofi hip-hop and jazz drum grooves (including half-time and broken-beat).
pub const GROOVES: &[DrumGroove] = &[
    // 0. Classic boom-bap
    DrumGroove {
        name: "boom-bap",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.65, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.20,
        ],
    },
    // 1. Dusty swing double-tap
    DrumGroove {
        name: "dusty-swing",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.45, 0.0, 0.0, 0.80, 0.70, 0.0, 0.0, 0.0, 0.0, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.18, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
        ],
    },
    // 2. Half-time chill (snare on beat 3)
    DrumGroove {
        name: "half-time",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.55, 0.0, 0.0, 0.0, 0.0, 0.65, 0.0, 0.0, 0.35, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.25, 0.0,
        ],
    },
    // 3. Broken-beat syncopation
    DrumGroove {
        name: "broken-beat",
        kick: [
            1.0, 0.0, 0.0, 0.70, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.85, 0.0, 0.0, 0.45, 0.0, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.90, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.25,
        ],
    },
    // 4. Neo-soul pocket
    DrumGroove {
        name: "neo-soul",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.80, 0.0, 0.0, 0.90, 0.0, 0.0, 0.0, 0.35, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.22, 0.0, 0.0, 1.0, 0.0, 0.0, 0.22,
        ],
    },
    // 5. Laid-back two-step
    DrumGroove {
        name: "two-step",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.85, 0.0, 0.80, 0.0, 0.0, 0.0, 0.0, 0.30,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
        ],
    },
    // 6. Sparse dub-lofi
    DrumGroove {
        name: "sparse-dub",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.75, 0.0, 0.0, 0.0, 0.0, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.20, 0.0,
        ],
    },
    // 7. Off-kilter Dilla bounce
    DrumGroove {
        name: "dilla-bounce",
        kick: [
            1.0, 0.0, 0.0, 0.50, 0.0, 0.0, 0.0, 0.85, 0.0, 0.65, 0.0, 0.0, 0.0, 0.0, 0.50, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.18, 1.0, 0.0, 0.0, 0.0,
        ],
    },
    // 8. Half-time syncopated
    DrumGroove {
        name: "half-time-sync",
        kick: [
            1.0, 0.0, 0.0, 0.55, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.70, 0.0, 0.0, 0.55, 0.0, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.25,
        ],
    },
    // 9. Broken-beat ghost pocket
    DrumGroove {
        name: "broken-ghost",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.60, 0.0, 0.0, 0.0, 0.0, 0.85, 0.0, 0.0, 0.0, 0.45, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 0.90, 0.0, 0.0, 0.22, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.85, 0.0,
        ],
    },
    // 10. Jazz-hop shuffle
    DrumGroove {
        name: "jazz-hop",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.65, 0.0, 0.55, 0.0, 0.0, 0.0, 0.0, 0.0, 0.40, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.20, 0.0, 0.0, 0.0, 0.20, 1.0, 0.0, 0.0, 0.0,
        ],
    },
    // 11. Deep four-beat chill
    DrumGroove {
        name: "four-chill",
        kick: [
            1.0, 0.0, 0.0, 0.0, 0.35, 0.0, 0.0, 0.0, 0.85, 0.0, 0.0, 0.50, 0.0, 0.0, 0.0, 0.0,
        ],
        snare: [
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.18,
        ],
    },
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PercKind {
    Hat,
    Shaker,
    Ride,
}

#[derive(Copy, Clone, Debug)]
pub struct HatPattern {
    pub name: &'static str,
    pub perc: PercKind,
    pub main: [f32; 16],
    pub open_hat: [f32; 16],
}

/// 6 hat and percussion patterns (8ths, sparse, 16th-ghost, shuffle, shaker, jazz ride).
pub const HAT_PATTERNS: &[HatPattern] = &[
    // 0. Classic steady 8th hats
    HatPattern {
        name: "classic-8ths",
        perc: PercKind::Hat,
        main: [
            0.95, 0.0, 0.90, 0.0, 0.95, 0.0, 0.90, 0.0, 0.95, 0.0, 0.90, 0.0, 0.95, 0.0, 0.90, 0.0,
        ],
        open_hat: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.32, 0.0,
        ],
    },
    // 1. Sparse quarter + offbeat hats
    HatPattern {
        name: "sparse-chill",
        perc: PercKind::Hat,
        main: [
            0.90, 0.0, 0.40, 0.0, 0.90, 0.0, 0.0, 0.0, 0.90, 0.0, 0.45, 0.0, 0.90, 0.0, 0.0, 0.0,
        ],
        open_hat: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.28, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.25, 0.0,
        ],
    },
    // 2. 16th-ghost lofi pocket
    HatPattern {
        name: "ghost-16ths",
        perc: PercKind::Hat,
        main: [
            0.95, 0.0, 0.85, 0.45, 0.95, 0.0, 0.85, 0.0, 0.95, 0.0, 0.85, 0.45, 0.95, 0.0, 0.85,
            0.30,
        ],
        open_hat: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.25, 0.0,
        ],
    },
    // 3. Swung shuffle hats
    HatPattern {
        name: "swung-shuffle",
        perc: PercKind::Hat,
        main: [
            0.95, 0.0, 0.0, 0.70, 0.95, 0.0, 0.0, 0.70, 0.95, 0.0, 0.0, 0.70, 0.95, 0.0, 0.0, 0.70,
        ],
        open_hat: [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.22, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ],
    },
    // 4. Soft 16th shaker groove
    HatPattern {
        name: "soft-shaker",
        perc: PercKind::Shaker,
        main: [
            0.90, 0.55, 0.80, 0.55, 0.90, 0.55, 0.80, 0.55, 0.90, 0.55, 0.80, 0.55, 0.90, 0.55,
            0.80, 0.55,
        ],
        open_hat: [0.0; 16],
    },
    // 5. Jazz ride spang-a-lang
    HatPattern {
        name: "jazz-ride",
        perc: PercKind::Ride,
        main: [
            0.95, 0.0, 0.0, 0.0, 0.95, 0.0, 0.0, 0.85, 0.95, 0.0, 0.0, 0.0, 0.95, 0.0, 0.0, 0.85,
        ],
        open_hat: [0.0; 16],
    },
];

/// 16 motif rhythm templates over a 2-bar (32-sixteenth) phrase: `(step, dur_steps)`.
pub const MOTIF_TEMPLATES: &[&[(u8, u8)]] = &[
    &[(0, 4), (6, 2), (8, 4), (16, 4), (22, 4)],
    &[(0, 6), (8, 4), (12, 4), (20, 4), (24, 6)],
    &[(4, 4), (10, 2), (12, 4), (16, 4), (20, 4), (26, 4)],
    &[(0, 4), (4, 2), (6, 4), (16, 6), (24, 4)],
    &[(2, 2), (4, 4), (12, 4), (18, 2), (20, 4), (28, 4)],
    &[(0, 6), (10, 4), (16, 4), (20, 2), (24, 6)],
    &[(0, 8), (12, 4), (16, 4), (24, 8)],
    &[(4, 6), (12, 4), (20, 6), (28, 4)],
    &[(0, 2), (2, 2), (4, 4), (10, 6), (20, 4), (26, 4)],
    &[(6, 4), (10, 4), (16, 6), (24, 2), (26, 4)],
    &[(0, 4), (8, 2), (10, 2), (12, 4), (18, 4), (24, 6)],
    &[(2, 4), (8, 6), (16, 4), (22, 2), (24, 4)],
    &[(0, 4), (6, 4), (12, 4), (20, 4), (26, 4), (30, 2)],
    &[(4, 4), (8, 4), (14, 2), (16, 6), (24, 6)],
    &[(0, 6), (6, 2), (8, 6), (20, 4), (26, 6)],
    &[(8, 4), (12, 4), (16, 2), (18, 4), (24, 6)],
];

/// Fixed-size anti-repetition history across consecutive tunes (zero heap allocation).
#[derive(Clone, Debug)]
pub struct TuneHistory {
    /// Ring buffer of the last 6 tunes' `(prog_a, prog_b)` pairs.
    recent_progs: [(usize, usize); 6],
    recent_len: usize,
    recent_write: usize,
    pub last_key: Option<u8>,
    pub last_chord_inst: Option<ChordInstrument>,
    pub last_lead_inst: Option<LeadInstrument>,
    pub last_groove: Option<usize>,
    pub last_structure: Option<usize>,
    pub last_bpm: Option<f32>,
}

impl TuneHistory {
    pub fn new() -> Self {
        Self {
            recent_progs: [(usize::MAX, usize::MAX); 6],
            recent_len: 0,
            recent_write: 0,
            last_key: None,
            last_chord_inst: None,
            last_lead_inst: None,
            last_groove: None,
            last_structure: None,
            last_bpm: None,
        }
    }

    pub fn used_progression_recently(&self, prog_idx: usize) -> bool {
        for &(a, b) in self.recent_progs.iter().take(self.recent_len) {
            if a == prog_idx || b == prog_idx {
                return true;
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        prog_a: usize,
        prog_b: usize,
        key_pc: u8,
        chord_inst: ChordInstrument,
        lead_inst: LeadInstrument,
        groove_idx: usize,
        structure_idx: usize,
        bpm: f32,
    ) {
        self.recent_progs[self.recent_write] = (prog_a, prog_b);
        self.recent_write = (self.recent_write + 1) % 6;
        if self.recent_len < 6 {
            self.recent_len += 1;
        }
        self.last_key = Some(key_pc);
        self.last_chord_inst = Some(chord_inst);
        self.last_lead_inst = Some(lead_inst);
        self.last_groove = Some(groove_idx);
        self.last_structure = Some(structure_idx);
        self.last_bpm = Some(bpm);
    }
}

impl Default for TuneHistory {
    fn default() -> Self {
        Self::new()
    }
}
