//! Choosing which Windows media session to show and handling late album art.

/// One media session as seen by the picker.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub id: String,
    pub playing: bool,
    /// When it last started playing or changed track (tick ms).
    pub last_active_ms: u64,
}

/// Which session to show: a playing one (the most recently started), else
/// the one Windows calls current, else the most recently active.
pub fn pick_session(list: &[SessionState], current: Option<&str>) -> Option<usize> {
    let is_current = |s: &SessionState| current.is_some_and(|id| id.eq_ignore_ascii_case(&s.id));
    list.iter()
        .enumerate()
        .max_by_key(|(_, s)| {
            let active = is_current(s);
            (s.playing, !s.playing && active, s.last_active_ms, active)
        })
        .map(|(i, _)| i)
}

/// How many times to look again for art that a player sends late.
pub const ART_RETRIES: u8 = 4;

/// Whether to read the track again for album art: browsers often send the
/// title first and the thumbnail a moment later, without another event.
pub fn art_retry_due(tries: u8) -> bool {
    tries < ART_RETRIES
}

/// The picture to show once the thumbnail was `read` again: not the last
/// track's (`before`) until the last look (`settled`), and what is shown
/// (`current`) stays when nothing was read.
pub fn choose_art<T: PartialEq>(read: Option<T>, current: Option<T>, before: Option<&T>, settled: bool) -> Option<T> {
    match read {
        None => current,
        Some(a) if !settled && before == Some(&a) => current,
        Some(a) => Some(a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, playing: bool, last_active_ms: u64) -> SessionState {
        SessionState { id: id.into(), playing, last_active_ms }
    }

    #[test]
    fn art_is_looked_at_a_few_times_after_each_new_track() {
        assert!(art_retry_due(0));
        assert!(art_retry_due(ART_RETRIES - 1));
        assert!(!art_retry_due(ART_RETRIES));
    }

    #[test]
    fn the_last_tracks_picture_is_not_taken_for_the_new_ones() {
        let (old, new) = ("old", "new");
        assert_eq!(choose_art(Some(old), None, Some(&old), false), None);
        assert_eq!(choose_art(Some(new), None, Some(&old), false), Some(new));
        assert_eq!(choose_art(Some(old), None, Some(&old), true), Some(old));
        assert_eq!(choose_art(None, Some(new), Some(&old), false), Some(new));
        assert_eq!(choose_art(Some(new), None, None, false), Some(new));
    }

    #[test]
    fn pick_session_prefers_playing_then_current() {
        let list = [session("a", false, 50), session("b", true, 10)];
        assert_eq!(pick_session(&list, Some("a")), Some(1));
        let paused = [session("a", false, 10), session("b", false, 50)];
        assert_eq!(pick_session(&paused, Some("a")), Some(0));
        assert_eq!(pick_session(&paused, None), Some(1));
    }
}
