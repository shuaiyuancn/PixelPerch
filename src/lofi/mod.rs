//! Endless generated lofi music, played locally with no samples and no network.

pub mod audio;
pub mod panel;
pub mod smtc;
pub mod sound;

use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::LofiMood;
use crate::lofi::sound::composer::TuneConfig;
use crate::lofi::sound::theory::Mood;

/// Summary of the tune currently rendered by the audio thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TuneInfo {
    pub mood: LofiMood,
    pub key_pc: u8,
    pub is_minor: bool,
    pub bpm: f32,
    pub tune_index: u64,
}

impl TuneInfo {
    pub fn from_tune(cfg: &TuneConfig, tune_index: u64) -> Self {
        Self {
            mood: mood_from_engine(cfg.mood),
            key_pc: cfg.key_pc,
            is_minor: cfg.is_minor,
            bpm: cfg.bpm,
            tune_index,
        }
    }
}

/// Commands received from Windows' media controls (media keys or Music tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCmd {
    Play,
    Pause,
    Next,
    Stop,
}

/// Events sent from the Lofi audio thread, SMTC callbacks, or the Lofi hotkey to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum LofiEvent {
    /// A new tune started (on initial play, next tune, mood change, or natural transition).
    Tune(TuneInfo),
    /// The audio device could not be opened or went away while playing.
    DeviceLost,
    /// A button was pressed in Windows' media controls.
    MediaKey(MediaCmd),
    /// Global Lofi hotkey toggled playback.
    TogglePlayPause,
}

pub const ALL_MOODS: [LofiMood; 3] = [LofiMood::Focus, LofiMood::Chill, LofiMood::Sleepy];

pub fn mood_to_engine(mood: LofiMood) -> Mood {
    match mood {
        LofiMood::Focus => Mood::Focus,
        LofiMood::Chill => Mood::Chill,
        LofiMood::Sleepy => Mood::Sleepy,
    }
}

pub fn mood_from_engine(mood: Mood) -> LofiMood {
    match mood {
        Mood::Focus => LofiMood::Focus,
        Mood::Chill => LofiMood::Chill,
        Mood::Sleepy => LofiMood::Sleepy,
    }
}

/// English display name (key for `tr`) for a mood.
pub fn mood_label(mood: LofiMood) -> &'static str {
    match mood {
        LofiMood::Focus => k!("Focus"),
        LofiMood::Chill => k!("Chill"),
        LofiMood::Sleepy => k!("Sleepy"),
    }
}

/// Maps a config volume percentage (`0..=100`, clamping higher values) to linear gain `0.0..=1.0`.
pub fn volume_to_gain(pct: u32) -> f32 {
    (pct.min(100) as f32) / 100.0
}

/// Maps a slider fraction (`0.0..=1.0`) to an integer percentage `0..=100`.
pub fn gain_to_volume(gain: f32) -> u32 {
    if !gain.is_finite() {
        return 0;
    }
    (gain.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// Musical key name from pitch class `0..12` and mode (e.g. `"D minor"`, `"F major"`).
pub fn key_name(key_pc: u8, is_minor: bool) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
    let tonic = NAMES[(key_pc % 12) as usize];
    let mode = if is_minor { "minor" } else { "major" };
    format!("{tonic} {mode}")
}

/// Compact description of the current tune (key and tempo).
pub fn tune_summary(t: &TuneInfo) -> String {
    format!("{} \u{00B7} {} BPM", key_name(t.key_pc, t.is_minor), t.bpm.round() as u32)
}

/// Track title shown in Windows' media controls and the Music tab.
pub fn media_title(mood: LofiMood) -> String {
    format!("Lofi: {}", mood_label(mood))
}

/// Artist / subtitle shown in Windows' media controls and the Music tab.
pub fn media_artist(tune: Option<&TuneInfo>) -> String {
    match tune {
        Some(t) => tune_summary(t),
        None => "PixelPerch".to_string(),
    }
}

/// Non-cryptographic seed from system time for fresh sessions.
pub fn time_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0x1234_5678_9ABC_DEF0);
    let lo = nanos as u64;
    let hi = (nanos >> 64) as u64;
    lo ^ hi.rotate_left(17) ^ 0xA076_1D64_78BD_642F
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mood_mapping_round_trips_every_mood() {
        for mood in ALL_MOODS {
            assert_eq!(mood_from_engine(mood_to_engine(mood)), mood);
        }
        assert_eq!(mood_to_engine(LofiMood::Focus), Mood::Focus);
        assert_eq!(mood_to_engine(LofiMood::Chill), Mood::Chill);
        assert_eq!(mood_to_engine(LofiMood::Sleepy), Mood::Sleepy);
    }

    #[test]
    fn volume_mapping_clamps_and_round_trips() {
        assert_eq!(volume_to_gain(0), 0.0);
        assert_eq!(volume_to_gain(50), 0.5);
        assert_eq!(volume_to_gain(75), 0.75);
        assert_eq!(volume_to_gain(100), 1.0);
        assert_eq!(volume_to_gain(250), 1.0);

        assert_eq!(gain_to_volume(-0.2), 0);
        assert_eq!(gain_to_volume(0.0), 0);
        assert_eq!(gain_to_volume(0.75), 75);
        assert_eq!(gain_to_volume(1.0), 100);
        assert_eq!(gain_to_volume(1.8), 100);
        assert_eq!(gain_to_volume(f32::NAN), 0);
    }

    #[test]
    fn media_controls_title_and_artist_match_mood_and_tune() {
        assert_eq!(media_title(LofiMood::Focus), "Lofi: Focus");
        assert_eq!(media_title(LofiMood::Chill), "Lofi: Chill");
        assert_eq!(media_title(LofiMood::Sleepy), "Lofi: Sleepy");

        assert_eq!(media_artist(None), "PixelPerch");
        let tune = TuneInfo { mood: LofiMood::Chill, key_pc: 2, is_minor: true, bpm: 73.6, tune_index: 1 };
        assert_eq!(media_artist(Some(&tune)), "D minor \u{00B7} 74 BPM");
        let maj = TuneInfo { mood: LofiMood::Focus, key_pc: 5, is_minor: false, bpm: 80.2, tune_index: 2 };
        assert_eq!(media_artist(Some(&maj)), "F major \u{00B7} 80 BPM");
    }

    #[test]
    fn key_name_wraps_pitch_class_safely() {
        assert_eq!(key_name(0, false), "C major");
        assert_eq!(key_name(10, true), "Bb minor");
        assert_eq!(key_name(14, true), "D minor");
    }
}
