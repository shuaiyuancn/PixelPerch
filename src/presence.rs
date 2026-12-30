//! Whether the island should be hidden, slim or normal, and hover dwell.
//! Pure logic; the Win32 side lives in `app.rs`.

use crate::config::{Dodge, Idle, IslandCfg, Rgba};
use crate::layout::{RectI, SizeClass};
use crate::listen::ListenStatus;

/// Pulse periods (ms) for the thin line's compositor glow animation.
pub const LINE_LISTEN_PERIOD_MS: i64 = 3000;
pub const LINE_WAIT_PERIOD_MS: i64 = 800;

/// What the thin line (`SizeClass::Slim`) should convey.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineState {
    /// Still, in `line_colour` (or the theme's usual look when unset).
    Idle,
    /// Slow glow while Listen is actively transcribing.
    Listening,
    /// Fast glow while a Claude Code session waits for input.
    Waiting,
}

/// Picks the thin line's state: waiting beats listening, and listening counts
/// only while Listen is on, not paused and actively capturing.
pub fn line_state(claude_waiting: bool, listen_enabled: bool, listen_paused: bool, listen_status: ListenStatus) -> LineState {
    if claude_waiting {
        return LineState::Waiting;
    }
    if listen_enabled && !listen_paused && listen_status.is_capturing() {
        return LineState::Listening;
    }
    LineState::Idle
}

/// How the thin line's colour/glow visual should be configured right now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineLook {
    /// Keep the island's usual theme look, with no glow animation.
    Theme,
    /// Still colour on the thin line, with no glow animation.
    Still(Rgba),
    /// Looping opacity pulse on the thin line with the given period (ms).
    Pulse { colour: Rgba, period_ms: i64 },
}

/// Computes the thin line's visual look. Only applies while the island is
/// visible and shown as the thin line (`SizeClass::Slim`), never on the open
/// island, clock, pill or popups.
pub fn line_look(size: SizeClass, visible: bool, state: LineState, cfg: &IslandCfg) -> LineLook {
    if !visible || size != SizeClass::Slim {
        return LineLook::Theme;
    }
    match state {
        LineState::Waiting => LineLook::Pulse { colour: cfg.line_waiting_colour, period_ms: LINE_WAIT_PERIOD_MS },
        LineState::Listening => LineLook::Pulse { colour: cfg.line_listening_colour, period_ms: LINE_LISTEN_PERIOD_MS },
        LineState::Idle => match cfg.line_colour {
            Some(c) => LineLook::Still(c),
            None => LineLook::Theme,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Presence {
    /// Not shown at all (fullscreen app, with `hide_in_fullscreen`).
    Hidden,
    /// A thin line at the top edge (a maximized window is under the island).
    Slim,
    Normal,
}

/// Decides how the island shows given what is on its monitor.
pub fn presence(fullscreen: bool, maximized: bool, cfg: &IslandCfg) -> Presence {
    if fullscreen && cfg.hide_in_fullscreen {
        return Presence::Hidden;
    }
    if (fullscreen || maximized) && cfg.dodge == Dodge::Slim {
        return Presence::Slim;
    }
    Presence::Normal
}

/// The size the island takes while closed; `live` is whether something
/// (music) is going on, and `music_line` keeps the thin line through it.
pub fn rest_size(presence: Presence, live: bool, idle: Idle, music_line: bool, music_title: bool) -> SizeClass {
    match (presence, live, idle) {
        (Presence::Slim, _, _) | (_, false, Idle::Line) => SizeClass::Slim,
        (_, true, _) if music_line => SizeClass::Slim,
        (_, true, _) if music_title => SizeClass::Music,
        (_, false, Idle::Clock) => SizeClass::Idle,
        _ => SizeClass::Collapsed,
    }
}

/// Tracks how long the pointer has rested on the closed island.
#[derive(Default)]
pub struct HoverDwell {
    since: Option<u64>,
    fired: bool,
    /// Set after the island closes: the pointer must leave before it can
    /// open again (otherwise a pointer resting on the closed island would
    /// reopen it straight away, over and over).
    blocked: bool,
}

impl HoverDwell {
    /// Feed the pointer state at `now_ms`; returns true once per stay, when
    /// the pointer has been inside for at least `delay_ms`.
    pub fn update(&mut self, inside: bool, now_ms: u64, delay_ms: u32) -> bool {
        if !inside {
            *self = Self::default();
            return false;
        }
        if self.blocked {
            return false;
        }
        let since = *self.since.get_or_insert(now_ms);
        if !self.fired && now_ms - since >= delay_ms as u64 {
            self.fired = true;
            return true;
        }
        false
    }

    pub fn block_until_leave(&mut self) {
        self.blocked = true;
    }
}

/// Whether the island should keep the monitor awake: only while it is visible,
/// open (`SizeClass::Expanded`) and the mouse pointer is over it.
pub fn keeps_display_on(size: SizeClass, visible: bool, pointer_inside: bool) -> bool {
    visible && size == SizeClass::Expanded && pointer_inside
}

/// The area that counts as "on the island" while it is open: its window
/// plus the strip above it up to the monitor's top edge (where the slim line
/// and the screen edge are), so resting there doesn't close it.
pub fn hover_zone(window: RectI, monitor_top: i32) -> RectI {
    RectI { top: monitor_top.min(window.top), ..window }
}

/// The area that counts as "on" the closed island. At the screen's top edge
/// that is the island: the edge stops the pointer on it. Below a bar
/// (`area_top` lower than `monitor_top`) nothing stops it there, and the slim
/// line is a few px tall, so the strip runs from the bar's edge (`clear` px
/// up) to at least `catch` px below the island's top.
pub fn catch_zone(island: RectI, area_top: i32, monitor_top: i32, clear: i32, catch: i32) -> RectI {
    if area_top <= monitor_top {
        return island;
    }
    RectI { top: area_top - clear, bottom: island.bottom.max(area_top + catch), ..island }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_a_bar_the_closed_island_catches_the_pointer_in_a_taller_strip() {
        let line = RectI { left: 900, top: 53, right: 1020, bottom: 57 };
        // At the screen's top edge the edge stops the pointer: the island as it is.
        assert_eq!(catch_zone(line, 0, 0, 5, 35), line);
        // Below a bar: from the bar's edge down to `catch` below it.
        assert_eq!(catch_zone(line, 53, 0, 5, 35), RectI { top: 48, bottom: 88, ..line });
        // An island taller than that keeps its own height.
        let tall = RectI { bottom: 120, ..line };
        assert_eq!(catch_zone(tall, 53, 0, 5, 35), RectI { top: 48, ..tall });
    }

    fn cfg(hide: bool, dodge: Dodge) -> IslandCfg {
        IslandCfg { hide_in_fullscreen: hide, dodge, ..IslandCfg::default() }
    }

    #[test]
    fn fullscreen_hides_when_enabled() {
        assert_eq!(presence(true, false, &cfg(true, Dodge::Slim)), Presence::Hidden);
    }

    #[test]
    fn fullscreen_without_hide_falls_back_to_dodge() {
        assert_eq!(presence(true, false, &cfg(false, Dodge::Slim)), Presence::Slim);
        assert_eq!(presence(true, false, &cfg(false, Dodge::Off)), Presence::Normal);
    }

    #[test]
    fn with_nothing_going_on_the_empty_pill_goes() {
        assert_eq!(rest_size(Presence::Normal, false, Idle::Clock, false, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Line, false, false), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Pill, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Slim, true, Idle::Clock, false, false), SizeClass::Slim);
    }

    #[test]
    fn music_can_keep_the_thin_line() {
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, true, false), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, true, false), SizeClass::Slim);
        // Without music the idle choice still decides.
        assert_eq!(rest_size(Presence::Normal, false, Idle::Clock, true, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, false, false), SizeClass::Collapsed);
    }

    #[test]
    fn music_can_show_its_title_on_a_wider_closed_island() {
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, false, true), SizeClass::Music);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Pill, false, true), SizeClass::Music);
        // The thin line, asked for, still wins; and without music nothing changes.
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, true, true), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Pill, false, true), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Slim, true, Idle::Clock, false, true), SizeClass::Slim);
    }

    #[test]
    fn maximized_goes_slim_unless_dodge_off() {
        assert_eq!(presence(false, true, &cfg(true, Dodge::Slim)), Presence::Slim);
        assert_eq!(presence(false, true, &cfg(true, Dodge::Off)), Presence::Normal);
        assert_eq!(presence(false, false, &cfg(true, Dodge::Slim)), Presence::Normal);
    }

    #[test]
    fn dwell_fires_once_after_delay_and_resets_on_leave() {
        let mut d = HoverDwell::default();
        assert!(!d.update(true, 1000, 250));
        assert!(!d.update(true, 1200, 250));
        assert!(d.update(true, 1250, 250));
        assert!(!d.update(true, 1400, 250), "fires once per stay");
        assert!(!d.update(false, 1500, 250));
        assert!(!d.update(true, 1600, 250));
        assert!(d.update(true, 1850, 250));
    }

    #[test]
    fn blocked_dwell_needs_a_leave_before_firing_again() {
        let mut d = HoverDwell::default();
        d.block_until_leave();
        assert!(!d.update(true, 0, 0));
        assert!(!d.update(true, 1000, 250), "still blocked while the pointer never left");
        assert!(!d.update(false, 1100, 250));
        assert!(!d.update(true, 1200, 250));
        assert!(d.update(true, 1450, 250));
    }

    #[test]
    fn hover_zone_reaches_the_monitor_top() {
        let w = RectI { left: 600, top: 10, right: 1300, bottom: 335 };
        let z = hover_zone(w, 0);
        assert_eq!(z, RectI { left: 600, top: 0, right: 1300, bottom: 335 });
        assert!(z.contains(900, 3), "pointer on the slim line counts as inside the open island");
    }

    #[test]
    fn zero_delay_fires_immediately() {
        let mut d = HoverDwell::default();
        assert!(d.update(true, 5, 0));
    }

    #[test]
    fn line_state_waiting_beats_listening_and_paused_or_off_is_idle() {
        // Waiting beats listening regardless of Listen's state.
        assert_eq!(line_state(true, true, false, ListenStatus::Listening), LineState::Waiting);
        assert_eq!(line_state(true, true, false, ListenStatus::SpeechHeard), LineState::Waiting);
        assert_eq!(line_state(true, false, false, ListenStatus::Off), LineState::Waiting);
        assert_eq!(line_state(true, true, true, ListenStatus::Paused), LineState::Waiting);

        // Listening is active only when enabled, not paused and actively capturing.
        assert_eq!(line_state(false, true, false, ListenStatus::Listening), LineState::Listening);
        assert_eq!(line_state(false, true, false, ListenStatus::SpeechHeard), LineState::Listening);

        // Listening is off while paused or disabled or unable to capture.
        assert_eq!(line_state(false, true, true, ListenStatus::Listening), LineState::Idle);
        assert_eq!(line_state(false, true, true, ListenStatus::Paused), LineState::Idle);
        assert_eq!(line_state(false, true, true, ListenStatus::PausedUntil), LineState::Idle);
        assert_eq!(line_state(false, true, false, ListenStatus::Paused), LineState::Idle);
        assert_eq!(line_state(false, true, false, ListenStatus::PausedUntil), LineState::Idle);
        assert_eq!(line_state(false, false, false, ListenStatus::Listening), LineState::Idle);
        assert_eq!(line_state(false, false, false, ListenStatus::Off), LineState::Idle);
        assert_eq!(line_state(false, true, false, ListenStatus::Off), LineState::Idle);
        assert_eq!(line_state(false, true, false, ListenStatus::NoKey), LineState::Idle);
        assert_eq!(line_state(false, true, false, ListenStatus::NoMicrophone), LineState::Idle);
        assert_eq!(line_state(false, true, false, ListenStatus::MicBlocked), LineState::Idle);
    }

    #[test]
    fn line_look_only_shows_on_the_visible_thin_line() {
        let mut cfg = IslandCfg::default();
        // Idle without custom colour keeps the theme's usual look.
        assert_eq!(line_look(SizeClass::Slim, true, LineState::Idle, &cfg), LineLook::Theme);
        // Idle with a custom colour is still (no pulse).
        let cyan = Rgba(0x2B, 0xE4, 0xEA, 0xFF);
        cfg.line_colour = Some(cyan);
        assert_eq!(line_look(SizeClass::Slim, true, LineState::Idle, &cfg), LineLook::Still(cyan));
        // Listening pulses slowly in red; waiting pulses fast in orange.
        assert_eq!(
            line_look(SizeClass::Slim, true, LineState::Listening, &cfg),
            LineLook::Pulse { colour: cfg.line_listening_colour, period_ms: LINE_LISTEN_PERIOD_MS }
        );
        assert_eq!(
            line_look(SizeClass::Slim, true, LineState::Waiting, &cfg),
            LineLook::Pulse { colour: cfg.line_waiting_colour, period_ms: LINE_WAIT_PERIOD_MS }
        );
        // Never shows when hidden or on any non-line size (open, clock, pill, popup).
        assert_eq!(line_look(SizeClass::Slim, false, LineState::Waiting, &cfg), LineLook::Theme);
        for other in [SizeClass::Idle, SizeClass::Collapsed, SizeClass::Music, SizeClass::Level, SizeClass::Popup, SizeClass::Expanded] {
            assert_eq!(line_look(other, true, LineState::Waiting, &cfg), LineLook::Theme, "{other:?}");
            assert_eq!(line_look(other, true, LineState::Listening, &cfg), LineLook::Theme, "{other:?}");
            assert_eq!(line_look(other, true, LineState::Idle, &cfg), LineLook::Theme, "{other:?}");
        }
    }

    #[test]
    fn display_stays_on_only_when_open_visible_and_pointed_at() {
        assert!(keeps_display_on(SizeClass::Expanded, true, true));
        // Open without the pointer (e.g. holds_open, finger, tab drag) does not hold the display.
        assert!(!keeps_display_on(SizeClass::Expanded, true, false));
        // Hidden or paused never holds the display.
        assert!(!keeps_display_on(SizeClass::Expanded, false, true));
        assert!(!keeps_display_on(SizeClass::Expanded, false, false));
        // Closed sizes and popups never hold the display, even under the pointer.
        for other in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed, SizeClass::Music, SizeClass::Level, SizeClass::Popup] {
            assert!(!keeps_display_on(other, true, true), "{other:?}");
            assert!(!keeps_display_on(other, true, false), "{other:?}");
        }
    }
}
