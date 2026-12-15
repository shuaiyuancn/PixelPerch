//! Small time-formatting and double-click confirmation helpers shared by kept tabs.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::i18n::{tr, trf};

/// Window for a second click to confirm a Clear action (ms).
const CLEAR_CONFIRM_MS: u64 = 3000;

/// Short "how long ago" for a card footer.
pub fn relative_time(now_ms: i64, at_ms: i64) -> String {
    let s = (now_ms - at_ms).max(0) / 1000;
    match s {
        0..60 => tr("now").into(),
        60..3600 => trf("{}m", &[&(s / 60)]),
        3600..86_400 => trf("{}h", &[&(s / 3600)]),
        _ => trf("{}d", &[&(s / 86_400)]),
    }
}

/// Clears only on a second click made soon after the first.
pub fn clear_confirmed(armed_at: Option<u64>, now: u64) -> bool {
    armed_at.is_some_and(|t| now.saturating_sub(t) <= CLEAR_CONFIRM_MS)
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_time_formats_seconds_minutes_hours_and_days() {
        assert_eq!(relative_time(10_000, 10_000), "now");
        assert_eq!(relative_time(120_000, 0), "2m");
        assert_eq!(relative_time(7_200_000, 0), "2h");
        assert_eq!(relative_time(172_800_000, 0), "2d");
    }

    #[test]
    fn clear_confirmation_expires() {
        assert!(clear_confirmed(Some(1000), 2500));
        assert!(!clear_confirmed(Some(1000), 5000));
        assert!(!clear_confirmed(None, 1000));
    }
}
