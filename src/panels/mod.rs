//! Panels shown in the expanded island, and their order from config.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use crate::config::{Config, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::Painter;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelId {
    Lofi,
    Claude,
    Listen,
    Calendar,
    Mail,
    Notes,
    Shelf,
    Notifications,
}

impl PanelId {
    pub fn config_name(self) -> &'static str {
        match self {
            PanelId::Lofi => "lofi",
            PanelId::Claude => "claude",
            PanelId::Listen => "listen",
            PanelId::Calendar => "calendar",
            PanelId::Mail => "mail",
            PanelId::Notes => "notes",
            PanelId::Shelf => "shelf",
            PanelId::Notifications => "notifications",
        }
    }

    pub fn from_config_name(s: &str) -> Option<PanelId> {
        match s.to_ascii_lowercase().as_str() {
            "lofi" => Some(PanelId::Lofi),
            "claude" => Some(PanelId::Claude),
            "listen" => Some(PanelId::Listen),
            "calendar" => Some(PanelId::Calendar),
            "mail" => Some(PanelId::Mail),
            "notes" => Some(PanelId::Notes),
            "shelf" => Some(PanelId::Shelf),
            "notifications" => Some(PanelId::Notifications),
            _ => None,
        }
    }

    /// The tab's name, in English: translate it with `tr` where it is shown.
    pub fn title(self) -> &'static str {
        match self {
            PanelId::Lofi => k!("Lofi"),
            PanelId::Claude => k!("Claude"),
            PanelId::Listen => k!("Listen"),
            PanelId::Calendar => k!("Calendar"),
            PanelId::Mail => k!("Mail"),
            PanelId::Notes => k!("Notes"),
            PanelId::Shelf => k!("File shelf"),
            PanelId::Notifications => k!("Notifications"),
        }
    }

    /// Segoe Fluent Icons glyph for the tab.
    pub fn glyph(self) -> char {
        match self {
            PanelId::Lofi => '\u{E7F6}',
            PanelId::Claude => '\u{E756}',
            PanelId::Listen => '\u{E720}',
            PanelId::Calendar => '\u{E787}',
            PanelId::Mail => '\u{E715}',
            PanelId::Notes => '\u{E70B}',
            PanelId::Shelf => '\u{E7B8}',
            PanelId::Notifications => '\u{EA8F}',
        }
    }
}

/// Panels in config order; unknown names and duplicates are dropped.
pub fn panel_order(names: &[String]) -> Vec<PanelId> {
    let mut out = Vec::new();
    for id in names.iter().filter_map(|n| PanelId::from_config_name(n)) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// `names` with the tabs in `shown` put in that order; the others (hidden on
/// this PC, unknown) stay where they are.
pub fn reordered(names: &[String], shown: &[PanelId]) -> Vec<String> {
    let mut next = shown.iter().map(|id| id.config_name().to_string());
    let mut out = Vec::new();
    for name in names {
        match PanelId::from_config_name(name) {
            Some(id) if shown.contains(&id) => out.extend(next.next()),
            _ => out.push(name.clone()),
        }
    }
    out.extend(next);
    out
}

/// What a panel may use while handling input or events.
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub tx: &'a EventSender,
    pub hwnd: HWND,
    pub dev: &'a RenderDevice,
}

/// A small live indicator shown on the collapsed strip (music playing, unread dot).
#[derive(Clone, Debug, PartialEq)]
pub struct StripIndicator {
    pub glyph: char,
    pub color: Rgba,
    /// A small count in the accent colour, drawn in place of the glyph (#73).
    pub badge: Option<String>,
}

/// One tab of the expanded island. Bool returns mean "needs redraw".
pub trait Panel {
    fn id(&self) -> PanelId;
    fn on_open(&mut self, ctx: &mut Ctx);
    fn on_close(&mut self, ctx: &mut Ctx);
    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>);
    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool;
    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool;
    fn strip_indicator(&self) -> Option<StripIndicator> {
        None
    }
    /// How often the open panel needs redrawing (e.g. a moving seek wave);
    /// `None` when it only changes on events.
    fn tick_ms(&self) -> Option<u32> {
        None
    }
    /// A typed character while the panel has keyboard focus.
    fn on_char(&mut self, _c: char, _ctx: &mut Ctx) -> bool {
        false
    }
    /// A key that types nothing (arrows) while the panel has the keyboard.
    fn on_key(&mut self, _key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        false
    }
    /// The mouse button went down at a point of the island; true: the panel
    /// wants to know where it goes (`on_press_move`) until it is up.
    fn on_press(&mut self, _x: f32, _y: f32, _ctx: &mut Ctx) -> bool {
        false
    }
    fn on_press_move(&mut self, _x: f32, _y: f32) {}
    /// The press `on_press` took is over: let go (`let_go`), or lost to
    /// another window. True: draw again.
    fn on_press_end(&mut self, _let_go: bool, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Where the pointer is (before a wheel turn).
    fn on_hover(&mut self, _x: f32, _y: f32) {}
    /// In use though the pointer is elsewhere: the island stays open.
    fn holds_open(&self) -> bool {
        false
    }
    /// Mouse wheel over the open panel (120 per notch, positive = away).
    fn on_wheel(&mut self, _delta: i32) -> bool {
        false
    }
    /// The island was shown or hidden (fullscreen app, paused).
    fn on_visibility(&mut self, _visible: bool) {}
    /// Popups the panel wants shown (new notifications).
    fn take_popups(&mut self) -> Vec<crate::popups::PopupKind> {
        Vec::new()
    }
    /// Listen tab's `(enabled_and_capturing, paused, status)` for the thin-line glow.
    fn listen_state(&self) -> Option<(bool, bool, crate::listen::ListenStatus)> {
        None
    }
}

/// What the closed island shows for a live activity (now playing).
#[derive(Clone)]
pub struct Live {
    pub art: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>,
    pub color: crate::config::Rgba,
    pub playing: bool,
    /// The song and who sings it, for the wider closed island.
    pub title: String,
    pub artist: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_order_keeps_config_order_drops_unknown_and_dupes() {
        let names = ["notes", "bogus", "lofi", "notes"].map(String::from);
        assert_eq!(panel_order(&names), [PanelId::Notes, PanelId::Lofi]);
    }

    #[test]
    fn reordering_leaves_tabs_not_shown_in_place() {
        let names = ["lofi", "listen", "notes"].map(String::from);
        assert_eq!(reordered(&names, &[PanelId::Notes, PanelId::Lofi]), ["notes", "listen", "lofi"]);
    }

    #[test]
    fn config_names_round_trip() {
        let names = crate::config::Config::default().panels;
        let order = panel_order(&names);
        assert_eq!(order.len(), names.len());
        assert_eq!(order.iter().map(|id| id.config_name()).collect::<Vec<_>>(), names);
        assert_eq!(PanelId::from_config_name("LOFI"), Some(PanelId::Lofi));
    }
}