//! The Claude tab: live Claude Code sessions (waiting first), per-session
//! context % and cost, 5-hour and 7-day plan bars, and one-click Connect /
//! Disconnect for `~/.claude/settings.json`.

use super::settings::{self, ConnectionState};
use super::{ClaudeStore, RateWindow, Session, SessionState, format_cost, format_reset, load_store, now_unix_s, open_session, sorted_sessions};
use crate::clipboard::panel::relative_time;
use crate::config::Rgba;
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::brand::{Brand, Brands};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD_H: f32 = 22.0;
const TOP_GAP: f32 = 6.0;
const BOT_GAP: f32 = 7.0;
const LIMITS_H: f32 = 36.0;
const ROW_H: f32 = 36.0;
const ROW_GAP: f32 = 5.0;
const WHEEL_STEP: f32 = 41.0;
const TICK_MS: u32 = 15_000;

const AMBER: Rgba = Rgba(0xFF, 0xB3, 0x40, 0xFF);
const GREEN: Rgba = Rgba(0x52, 0xD1, 0x7A, 0xFF);
const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);
const INK: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);

#[derive(Clone, Debug, PartialEq)]
pub enum ClaudeAction {
    Connect,
    Disconnect,
    Open(usize),
}

pub struct ClaudePanel {
    store: ClaudeStore,
    connection: ConnectionState,
    error: Option<String>,
    /// Snapshot of session ids in drawn order, for matching clicks.
    shown_ids: Vec<String>,
    scroll: f32,
    brands: Brands,
    /// Fixed time for deterministic pictures/tests; None uses system clock.
    now_override: Option<i64>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

impl ClaudePanel {
    pub fn new() -> Self {
        Self {
            store: ClaudeStore::default(),
            connection: ConnectionState::Disconnected,
            error: None,
            shown_ids: Vec::new(),
            scroll: 0.0,
            brands: Brands::default(),
            now_override: None,
        }
    }

    fn now_s(&self) -> i64 {
        self.now_override.unwrap_or_else(now_unix_s)
    }

    fn refresh(&mut self) {
        self.store = load_store();
        self.connection = settings::check_current();
    }

    fn draw_disconnected(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let moved = self.connection == ConnectionState::Moved;

        let logo_size = 28.0;
        let has_err = self.error.is_some();
        let block_h = logo_size + 8.0 + 20.0 + 18.0 + 14.0 + 30.0 + if has_err { 22.0 } else { 0.0 };
        let top = area.y + ((area.h - block_h) / 2.0).max(4.0);

        let logo = RectF { x: area.x + (area.w - logo_size) / 2.0, y: top, w: logo_size, h: logo_size };
        self.brands.draw(p, Brand::Claude, logo);

        let title = if moved { tr("PixelPerch moved") } else { tr("Claude Code") };
        let sub = if moved {
            tr("Connect again to update PixelPerch's path in Claude Code.")
        } else {
            tr("See live sessions, alerts and usage from Claude Code hooks.")
        };
        let title_y = logo.y + logo.h + 8.0;
        p.text(
            title,
            RectF { x: area.x + 12.0, y: title_y, w: area.w - 24.0, h: 20.0 },
            &TextStyle { size: 14.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() },
        );
        p.text(
            sub,
            RectF { x: area.x + 12.0, y: title_y + 20.0, w: area.w - 24.0, h: 18.0 },
            &TextStyle { size: 11.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() },
        );

        let btn_y = title_y + 52.0;
        let label = tr("Connect Claude Code");
        let btn_st = TextStyle { size: 12.5, weight: 600, color: INK, align: Align::Center, ..TextStyle::default() };
        let btn_w = (p.text_width(label, &btn_st).ceil() + 28.0).clamp(150.0, area.w - 32.0);
        if moved {
            let disc_label = tr("Disconnect");
            let disc_st = TextStyle { size: 12.0, weight: 500, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            let disc_w = (p.text_width(disc_label, &disc_st).ceil() + 22.0).max(88.0);
            let total_w = btn_w + 8.0 + disc_w;
            let start_x = area.x + (area.w - total_w) / 2.0;
            let btn = RectF { x: start_x, y: btn_y, w: btn_w, h: 30.0 };
            p.round_rect(btn, 15.0, theme.accent);
            p.text(label, btn, &btn_st);
            hits.push(HitRegion { rect: btn, action: Action::Claude(ClaudeAction::Connect), drag: false });

            let disc = RectF { x: btn.x + btn.w + 8.0, y: btn_y, w: disc_w, h: 30.0 };
            p.round_rect(disc, 15.0, faint(theme.text, 0x16));
            p.text(disc_label, disc, &disc_st);
            hits.push(HitRegion { rect: disc, action: Action::Claude(ClaudeAction::Disconnect), drag: false });
        } else {
            let btn = RectF { x: area.x + (area.w - btn_w) / 2.0, y: btn_y, w: btn_w, h: 30.0 };
            p.round_rect(btn, 15.0, theme.accent);
            p.text(label, btn, &btn_st);
            hits.push(HitRegion { rect: btn, action: Action::Claude(ClaudeAction::Connect), drag: false });
        }

        if let Some(err) = &self.error {
            p.text(
                err,
                RectF { x: area.x + 12.0, y: btn_y + 36.0, w: area.w - 24.0, h: 18.0 },
                &TextStyle { size: 11.0, color: DANGER, align: Align::Center, ..TextStyle::default() },
            );
        }
    }

    fn draw_connected(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let now = self.now_s();
        let sessions: Vec<Session> = sorted_sessions(&self.store, now).into_iter().cloned().collect();
        self.shown_ids = sessions.iter().map(|s| s.id.clone()).collect();

        // --- Header ---
        let head = RectF { h: HEAD_H, ..area };
        let logo = RectF { x: head.x, y: head.y + 4.0, w: 14.0, h: 14.0 };
        self.brands.draw(p, Brand::Claude, logo);

        let disc_label = tr("Disconnect");
        let disc_st = TextStyle { size: 10.5, weight: 500, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        let disc_w = (p.text_width(disc_label, &disc_st).ceil() + 18.0).max(74.0);
        let disc = RectF { x: head.x + head.w - disc_w, y: head.y + 1.0, w: disc_w, h: HEAD_H - 2.0 };
        p.round_rect(disc, disc.h / 2.0, faint(theme.text, 0x14));
        p.text(disc_label, disc, &disc_st);
        hits.push(HitRegion { rect: disc, action: Action::Claude(ClaudeAction::Disconnect), drag: false });

        let title_st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let heading = tr("Claude Code");
        let heading_w = p.text_width(heading, &title_st).ceil() + 4.0;
        p.text(heading, RectF { x: head.x + 20.0, y: head.y, w: heading_w, h: HEAD_H }, &title_st);

        let waiting_n = sessions.iter().filter(|s| s.state == SessionState::Waiting).count();
        let summary_x = head.x + 20.0 + heading_w + 6.0;
        let summary_w = (disc.x - 8.0 - summary_x).max(0.0);
        if let Some(err) = &self.error {
            p.text(err, RectF { x: summary_x, y: head.y, w: summary_w, h: HEAD_H }, &TextStyle { size: 11.0, color: DANGER, ..TextStyle::default() });
        } else if waiting_n > 0 {
            let msg = trf("{} waiting", &[&waiting_n]);
            p.text(&msg, RectF { x: summary_x, y: head.y, w: summary_w, h: HEAD_H }, &TextStyle { size: 11.0, weight: 600, color: AMBER, ..TextStyle::default() });
        } else if !sessions.is_empty() {
            let msg = if sessions.len() == 1 { tr("1 session").into() } else { trf("{} sessions", &[&sessions.len()]) };
            p.text(&msg, RectF { x: summary_x, y: head.y, w: summary_w, h: HEAD_H }, &TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() });
        }

        // --- Plan rate-limit bars at bottom (when known) ---
        let has_limits = !self.store.rate_limits.is_empty();
        let list_top = head.y + head.h + TOP_GAP;
        let list_bottom = if has_limits { area.y + area.h - LIMITS_H - BOT_GAP } else { area.y + area.h };
        let list = RectF { x: area.x, y: list_top, w: area.w, h: (list_bottom - list_top).max(0.0) };

        if sessions.is_empty() {
            let mid = list.y + list.h / 2.0;
            p.text(
                tr("No active sessions"),
                RectF { x: list.x, y: mid - 18.0, w: list.w, h: 18.0 },
                &TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() },
            );
            p.text(
                tr("Start a session in Claude Code to see it here."),
                RectF { x: list.x, y: mid + 2.0, w: list.w, h: 16.0 },
                &TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() },
            );
        } else {
            let total_h = sessions.len() as f32 * (ROW_H + ROW_GAP) - ROW_GAP;
            self.scroll = self.scroll.min(total_h - list.h).max(0.0);
            p.push_clip(list);
            for (i, s) in sessions.iter().enumerate() {
                let row = RectF { x: list.x, y: list.y + i as f32 * (ROW_H + ROW_GAP) - self.scroll, w: list.w, h: ROW_H };
                if row.y + row.h <= list.y || row.y >= list.y + list.h {
                    continue;
                }
                draw_session_row(p, row, s, now);
                let top = row.y.max(list.y);
                let seen = RectF { y: top, h: (row.y + row.h).min(list.y + list.h) - top, ..row };
                hits.push(HitRegion { rect: seen, action: Action::Claude(ClaudeAction::Open(i)), drag: false });
            }
            p.pop_clip();
        }

        if has_limits {
            let bar_area = RectF { x: area.x, y: area.y + area.h - LIMITS_H, w: area.w, h: LIMITS_H };
            draw_rate_limits(p, bar_area, self.store.rate_limits.five_hour, self.store.rate_limits.seven_day, now);
        }
    }
}

fn state_label_and_color(state: SessionState, accent: Rgba) -> (&'static str, Rgba) {
    match state {
        SessionState::Waiting => (tr("Waiting for you"), AMBER),
        SessionState::Working => (tr("Working"), accent),
        SessionState::Done => (tr("Done"), GREEN),
    }
}

fn usage_summary(s: &Session) -> String {
    let mut parts = Vec::new();
    if let Some(m) = s.model.as_deref().filter(|m| !m.is_empty()) {
        parts.push(short_model(m));
    }
    if let Some(pct) = s.context_pct {
        parts.push(format!("{}%", pct.round() as u32));
    }
    if let Some(usd) = s.cost_usd {
        parts.push(format_cost(usd));
    }
    parts.join(" · ")
}

/// Shortens raw model IDs like `"claude-opus-4-6"` to `"Opus"`, keeping
/// already-short display names as they are.
fn short_model(m: &str) -> String {
    let lower = m.to_ascii_lowercase();
    if lower.contains("opus") && lower.starts_with("claude-") {
        "Opus".into()
    } else if lower.contains("sonnet") && lower.starts_with("claude-") {
        "Sonnet".into()
    } else if lower.contains("haiku") && lower.starts_with("claude-") {
        "Haiku".into()
    } else {
        m.to_string()
    }
}

fn draw_session_row(p: &mut Painter, r: RectF, s: &Session, now_s: i64) {
    let theme = p.theme.clone();
    let (bg, border) = match s.state {
        SessionState::Waiting => (faint(AMBER, 0x24), Some(faint(AMBER, 0x66))),
        SessionState::Working => (faint(theme.text, 0x15), None),
        SessionState::Done => (faint(theme.text, 0x0D), None),
    };
    p.round_rect(r, 10.0, bg);
    if let Some(b) = border {
        p.round_rect_stroke(r, 10.0, 1.0, b);
    }

    let (state_text, dot_color) = state_label_and_color(s.state, theme.accent);
    p.circle(r.x + 12.0, r.y + r.h / 2.0, 3.5, dot_color);

    let stats = usage_summary(s);
    let age = relative_time(now_s * 1000, s.state_changed_at * 1000);

    let stats_st = TextStyle { size: 10.5, weight: 500, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
    let age_st = TextStyle { size: 10.5, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
    let right_w = p
        .text_width(&stats, &stats_st)
        .max(p.text_width(&age, &age_st))
        .ceil()
        .clamp(36.0, 150.0);
    let right_x = r.x + r.w - 10.0 - right_w;

    let left_x = r.x + 23.0;
    let left_w = (right_x - 8.0 - left_x).max(40.0);

    // Top line: session title (left), usage stats (right)
    let title = s.display_title();
    p.text(
        title,
        RectF { x: left_x, y: r.y + 3.0, w: left_w, h: 16.0 },
        &TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() },
    );
    if !stats.is_empty() {
        p.text(&stats, RectF { x: right_x, y: r.y + 4.0, w: right_w, h: 15.0 }, &stats_st);
    }

    // Bottom line: state + folder (left), relative time (right)
    let state_color = match s.state {
        SessionState::Waiting => AMBER,
        SessionState::Working => theme.accent,
        SessionState::Done => theme.subtext,
    };
    let state_st = TextStyle { size: 10.5, weight: if s.state == SessionState::Waiting { 600 } else { 500 }, color: state_color, ..TextStyle::default() };
    let state_w = p.text_width(state_text, &state_st).ceil().min(left_w);
    p.text(state_text, RectF { x: left_x, y: r.y + 19.0, w: state_w, h: 14.0 }, &state_st);

    if !s.folder.is_empty() && left_w > state_w + 16.0 {
        let folder_label = format!(" · {}", s.folder);
        p.text(
            &folder_label,
            RectF { x: left_x + state_w, y: r.y + 19.0, w: left_w - state_w, h: 14.0 },
            &TextStyle { size: 10.5, color: theme.subtext, ..TextStyle::default() },
        );
    }
    p.text(&age, RectF { x: right_x, y: r.y + 19.0, w: right_w, h: 14.0 }, &age_st);
}

fn draw_rate_limits(p: &mut Painter, area: RectF, five: Option<RateWindow>, seven: Option<RateWindow>, now_s: i64) {
    match (five, seven) {
        (Some(a), Some(b)) => {
            let gap = 8.0;
            let w = (area.w - gap) / 2.0;
            draw_limit_card(p, RectF { w, ..area }, tr("5h limit"), a, now_s);
            draw_limit_card(p, RectF { x: area.x + w + gap, w, ..area }, tr("7d limit"), b, now_s);
        }
        (Some(a), None) => draw_limit_card(p, area, tr("5h limit"), a, now_s),
        (None, Some(b)) => draw_limit_card(p, area, tr("7d limit"), b, now_s),
        (None, None) => {}
    }
}

fn draw_limit_card(p: &mut Painter, r: RectF, label: &str, w: RateWindow, now_s: i64) {
    let theme = p.theme.clone();
    p.round_rect(r, 9.0, faint(theme.text, 0x10));

    let pad = 9.0;
    let inner_w = (r.w - 2.0 * pad).max(20.0);
    let pct = w.used_pct.round() as u32;
    let right_text = match w.resets_at.and_then(|t| format_reset(t, now_s)) {
        Some(rem) => trf("{}% · resets in {}", &[&pct, &rem]),
        None => format!("{pct}%"),
    };

    let label_st = TextStyle { size: 10.5, weight: 600, color: theme.text, ..TextStyle::default() };
    let right_st = TextStyle { size: 10.5, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
    let label_w = (p.text_width(label, &label_st).ceil() + 4.0).min(inner_w * 0.45);
    p.text(label, RectF { x: r.x + pad, y: r.y + 5.0, w: label_w, h: 14.0 }, &label_st);
    p.text(
        &right_text,
        RectF { x: r.x + pad + label_w, y: r.y + 5.0, w: inner_w - label_w, h: 14.0 },
        &right_st,
    );

    let bar_color = if w.used_pct >= 85.0 {
        DANGER
    } else if w.used_pct >= 70.0 {
        AMBER
    } else {
        theme.accent
    };
    p.progress(RectF { x: r.x + pad, y: r.y + 23.0, w: inner_w, h: 5.0 }, w.used_pct / 100.0, bar_color);
}

impl Panel for ClaudePanel {
    fn id(&self) -> PanelId {
        PanelId::Claude
    }

    fn on_open(&mut self, _ctx: &mut Ctx) {
        self.error = None;
        self.refresh();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.scroll = 0.0;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        if self.connection != ConnectionState::Connected {
            self.draw_disconnected(p, area, hits);
        } else {
            self.draw_connected(p, area, hits);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Claude(a) = a else { return false };
        match a {
            ClaudeAction::Connect => match settings::connect_current() {
                Ok(()) => {
                    self.error = None;
                    self.refresh();
                }
                Err(e) => {
                    self.error = Some(e.message());
                }
            },
            ClaudeAction::Disconnect => match settings::disconnect_current() {
                Ok(()) => {
                    self.error = None;
                    self.refresh();
                }
                Err(e) => {
                    self.error = Some(e.message());
                }
            },
            ClaudeAction::Open(i) => {
                if let Some(id) = self.shown_ids.get(*i)
                    && let Some(s) = self.store.sessions.iter().find(|s| &s.id == id)
                {
                    let (title, folder) = (s.display_title().to_string(), s.folder.clone());
                    open_session(&title, &folder);
                    ctx.tx.send(AppEvent::CloseIsland);
                }
                return false;
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        if matches!(e, AppEvent::ClaudeChanged) {
            self.store = load_store();
            return true;
        }
        false
    }

    fn tick_ms(&self) -> Option<u32> {
        (self.connection == ConnectionState::Connected && (!self.store.sessions.is_empty() || !self.store.rate_limits.is_empty()))
            .then_some(TICK_MS)
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.connection != ConnectionState::Connected || self.store.sessions.is_empty() {
            return false;
        }
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::{RateLimits, RateWindow};

    fn sample_panel(now: i64) -> ClaudePanel {
        let mut p = ClaudePanel::new();
        p.connection = ConnectionState::Connected;
        p.now_override = Some(now);
        p.store = ClaudeStore {
            sessions: vec![
                Session {
                    id: "s1".into(),
                    title: "Fix dock hide on top edge".into(),
                    folder: "PixelPerch".into(),
                    state: SessionState::Waiting,
                    state_changed_at: now - 45,
                    last_seen_at: now - 45,
                    turn_ended_at: None,
                    cost_usd: Some(0.42),
                    context_pct: Some(54.0),
                    model: Some("Opus".into()),
                },
                Session {
                    id: "s2".into(),
                    title: "Refactor audio endpoint watcher and reconnect tests".into(),
                    folder: "audio-core".into(),
                    state: SessionState::Working,
                    state_changed_at: now - 3 * 60,
                    last_seen_at: now - 20,
                    turn_ended_at: None,
                    cost_usd: Some(0.18),
                    context_pct: Some(28.0),
                    model: Some("Sonnet".into()),
                },
                Session {
                    id: "s3".into(),
                    title: "Update release notes for 1.2.11".into(),
                    folder: "docs-site".into(),
                    state: SessionState::Done,
                    state_changed_at: now - 22 * 60,
                    last_seen_at: now - 22 * 60,
                    turn_ended_at: None,
                    cost_usd: Some(0.07),
                    context_pct: Some(14.0),
                    model: Some("Haiku".into()),
                },
            ],
            rate_limits: RateLimits {
                five_hour: Some(RateWindow { used_pct: 38.0, resets_at: Some(now + 2 * 3600 + 15 * 60) }),
                seven_day: Some(RateWindow { used_pct: 62.0, resets_at: Some(now + 3 * 86_400 + 4 * 3600) }),
            },
        };
        p
    }

    #[test]
    fn disconnected_panel_offers_connect_control() {
        let mut panel = ClaudePanel::new();
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("claude-disconnected", 504, 198, |p| {
            panel.draw(p, RectF { x: 0.0, y: 0.0, w: 504.0, h: 198.0 }, &mut hits);
        });
        assert!(hits.iter().any(|h| h.action == Action::Claude(ClaudeAction::Connect)));
    }

    #[test]
    fn connected_panel_draws_waiting_first_with_open_hits() {
        let mut panel = sample_panel(1_700_000_000);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("claude-connected", 504, 198, |p| {
            panel.draw(p, RectF { x: 0.0, y: 0.0, w: 504.0, h: 198.0 }, &mut hits);
        });
        assert_eq!(panel.shown_ids, ["s1", "s2", "s3"]);
        assert!(hits.iter().any(|h| h.action == Action::Claude(ClaudeAction::Open(0))));
        assert!(hits.iter().any(|h| h.action == Action::Claude(ClaudeAction::Open(1))));
        assert!(hits.iter().any(|h| h.action == Action::Claude(ClaudeAction::Open(2))));
        assert!(hits.iter().any(|h| h.action == Action::Claude(ClaudeAction::Disconnect)));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_claude() {
        let mut panel = sample_panel(1_700_000_000);
        crate::ui::painter::shot::tab(PanelId::Claude, |p, area, hits| panel.draw(p, area, hits));
    }
}
