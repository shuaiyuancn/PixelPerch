//! Background transcription of microphone ("Me") and speaker loopback ("Others")
//! into daily Markdown logs through Gemini 3.5 Transcribe, ported from Buddy.

#[cfg(not(feature = "store"))]
pub mod capture;
pub mod gemini;
pub mod mixer;
pub mod panel;
pub mod transcript;
pub mod vad;

use chrono::{Duration, NaiveDateTime};

pub use transcript::TranscriptLine;

/// Which audio device list is open in the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Mic,
    Speaker,
}

/// An active Windows audio endpoint (mic or speaker).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// Current operational state shown in the Listen tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenStatus {
    Off,
    NoKey,
    NoMicrophone,
    MicBlocked,
    Paused,
    PausedUntil,
    Listening,
    SpeechHeard,
}

impl ListenStatus {
    /// True while Listen is actively capturing audio (not off, paused or blocked).
    pub fn is_capturing(self) -> bool {
        matches!(self, ListenStatus::Listening | ListenStatus::SpeechHeard)
    }
}

/// Pause state shared between the panel and the background capture worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseMode {
    Active,
    Indefinite,
    Until(NaiveDateTime),
}

/// Events sent from the Listen worker/upload threads or the Listen hotkey to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum ListenEvent {
    Status(ListenStatus),
    Devices { mics: Vec<AudioDevice>, speakers: Vec<AudioDevice> },
    TranscriptUpdated(Vec<TranscriptLine>),
    AutoResumed,
    Error(&'static str),
    /// Global Listen hotkey toggled capture on or off.
    ToggleEnabled,
}

/// Local date-time for "8:00 tomorrow" relative to `now`.
pub fn next_8am_tomorrow(now: NaiveDateTime) -> NaiveDateTime {
    let tomorrow = now.date() + Duration::days(1);
    tomorrow.and_hms_opt(8, 0, 0).unwrap_or(now)
}

/// Selects the pinned device when connected, otherwise falls back to the system
/// default (or the first device if none is flagged default).
pub fn resolve_selected_device<'a>(devices: &'a [AudioDevice], preferred_id: &str) -> Option<&'a AudioDevice> {
    if !preferred_id.is_empty()
        && let Some(found) = devices.iter().find(|d| d.id == preferred_id)
    {
        return Some(found);
    }
    devices.iter().find(|d| d.default).or_else(|| devices.first())
}

/// True when the user pinned an endpoint id that is not currently connected.
pub fn pinned_is_unplugged(devices: &[AudioDevice], preferred_id: &str) -> bool {
    !preferred_id.is_empty() && !devices.iter().any(|d| d.id == preferred_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn pause_until_8am_always_targets_8am_on_the_next_calendar_day() {
        let evening = NaiveDate::from_ymd_opt(2026, 5, 10).unwrap().and_hms_opt(22, 30, 0).unwrap();
        assert_eq!(
            next_8am_tomorrow(evening),
            NaiveDate::from_ymd_opt(2026, 5, 11).unwrap().and_hms_opt(8, 0, 0).unwrap()
        );
        let early_morning = NaiveDate::from_ymd_opt(2026, 5, 10).unwrap().and_hms_opt(6, 15, 0).unwrap();
        assert_eq!(
            next_8am_tomorrow(early_morning),
            NaiveDate::from_ymd_opt(2026, 5, 11).unwrap().and_hms_opt(8, 0, 0).unwrap()
        );
    }

    #[test]
    fn unplugged_pinned_device_falls_back_to_system_default() {
        let devs = vec![
            AudioDevice { id: "a".into(), name: "Desk Mic".into(), default: false },
            AudioDevice { id: "b".into(), name: "Built-in Mic".into(), default: true },
        ];
        assert_eq!(resolve_selected_device(&devs, "a").map(|d| d.id.as_str()), Some("a"));
        assert!(!pinned_is_unplugged(&devs, "a"));

        assert_eq!(resolve_selected_device(&devs, "missing").map(|d| d.id.as_str()), Some("b"));
        assert!(pinned_is_unplugged(&devs, "missing"));

        assert_eq!(resolve_selected_device(&devs, "").map(|d| d.id.as_str()), Some("b"));
        assert!(!pinned_is_unplugged(&devs, ""));
    }
}
