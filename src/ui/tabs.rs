//! The row of panel tabs at the top of the expanded island.

use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::Painter;

pub const TAB_ROW_HEIGHT: f32 = 40.0;
const TAB_SIZE: f32 = 32.0;
/// The room between a tab's content and the island's sides and bottom.
const PANEL_INSET: f32 = 16.0;
const TAB_GAP: f32 = 4.0;

/// Kept free on both sides of the tabs.
const SIDE: f32 = 44.0;

/// Where `tabs` tabs go: the first one's left edge, and how far it is from
/// one to the next. Many move closer together.
fn row(full: RectF, tabs: usize) -> (f32, f32) {
    let n = tabs.max(1) as f32;
    let step = ((full.w - 2.0 * SIDE) / n).min(TAB_SIZE + TAB_GAP);
    (full.x + (full.w - n * step) / 2.0, step)
}

const SLIDE_MS: u64 = 180;

/// Position in tab slots, so the marker follows the row at any width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    slot: f32,
    stretch: f32,
}

impl Marker {
    fn resting(index: usize) -> Self {
        Self { slot: index as f32, stretch: 0.0 }
    }
}

#[derive(Default)]
pub struct TabSlide {
    slide: Option<(Marker, usize, u64)>,
}

impl TabSlide {
    pub fn start(&mut self, old: usize, new: usize, now: u64) {
        // A second wheel step can arrive before the first one finishes.
        let from = self.frame(now).unwrap_or_else(|| Marker::resting(old));
        self.slide = Some((from, new, now));
    }

    pub fn frame(&mut self, now: u64) -> Option<Marker> {
        let (from, to, start) = self.slide?;
        let elapsed = now.saturating_sub(start);
        if elapsed >= SLIDE_MS {
            self.slide = None;
            return None;
        }
        let t = elapsed as f32 / SLIDE_MS as f32;
        let ease = t * t * (3.0 - 2.0 * t);
        let slot = from.slot + (to as f32 - from.slot) * ease;
        let stretch = (4.0 * t * (1.0 - t)).max(from.stretch * (1.0 - ease));
        Some(Marker { slot, stretch })
    }

    pub fn running(&self) -> bool {
        self.slide.is_some()
    }
}

/// Draws tab icons centred in the top row (the active one bright with a dot
/// under it) and returns the remaining area.
pub fn draw_tabs(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, marker: Option<Marker>, hits: &mut Vec<HitRegion>) -> RectF {
    let (mut x, step) = row(full, order.len());
    let y = full.y + (TAB_ROW_HEIGHT - TAB_SIZE) / 2.0 + 4.0;
    let theme = p.theme.clone();
    let left = x;
    for (index, &id) in order.iter().enumerate() {
        let r = RectF { x, y, w: step, h: TAB_SIZE };
        let selected = id == active;
        let color = if selected { theme.text } else { theme.subtext };
        p.icon(id.glyph(), RectF { h: TAB_SIZE - 6.0, ..r }, 15.0, color);
        if selected {
            let dot = marker.unwrap_or_else(|| Marker::resting(index));
            let center = left + (dot.slot + 0.5) * step;
            let w = 4.0 + 10.0 * dot.stretch;
            let rect = RectF { x: center - w / 2.0, y: r.y + TAB_SIZE - 6.0, w, h: 4.0 };
            p.round_rect(rect, 1.0 + dot.stretch, theme.text);
        }
        hits.push(HitRegion { rect: r, action: Action::SelectTab(id), drag: false });
        x += step;
    }
    // The same room at the sides and below (#22).
    RectF { x: full.x + PANEL_INSET, y: full.y + TAB_ROW_HEIGHT + 6.0, w: full.w - 2.0 * PANEL_INSET, h: full.h - TAB_ROW_HEIGHT - 6.0 - PANEL_INSET }
}

/// One wheel notch (Windows' WHEEL_DELTA).
const NOTCH: i32 = 120;

/// Turns wheel and touchpad steps into tab moves: one tab per notch, so a
/// swipe goes as far as the fingers do.
#[derive(Default)]
pub struct TabWheel {
    acc: i32,
}

impl TabWheel {
    /// Adds `delta` (positive: towards the next tab); returns how many tabs
    /// to move.
    pub fn turn(&mut self, delta: i32) -> i32 {
        // Turning back drops what was left of the other way.
        if delta.signum() == -self.acc.signum() {
            self.acc = 0;
        }
        self.acc += delta;
        let steps = self.acc / NOTCH;
        self.acc -= steps * NOTCH;
        steps
    }
}

/// The tab `step` away from `active` among `count`, stopping at the ends.
pub fn step_tab(active: usize, count: usize, step: i32) -> usize {
    (active as i64 + step as i64).clamp(0, count.saturating_sub(1) as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_stretches_then_returns_to_rest() {
        let mut slide = TabSlide::default();
        slide.start(1, 5, 100);
        assert_eq!(slide.frame(100), Some(Marker::resting(1)));
        assert_eq!(slide.frame(100 + SLIDE_MS / 2), Some(Marker { slot: 3.0, stretch: 1.0 }));
        assert_eq!(slide.frame(100 + SLIDE_MS), None);
        assert!(!slide.running());
    }

    #[test]
    fn a_quick_reversal_starts_where_the_marker_is() {
        let mut slide = TabSlide::default();
        slide.start(0, 4, 0);
        let now = SLIDE_MS / 2;
        let before = slide.frame(now);
        slide.start(4, 0, now);
        assert_eq!(slide.frame(now), before);
        assert_eq!(slide.frame(now + SLIDE_MS / 2).unwrap().slot, 1.0);
    }

    #[test]
    fn many_tabs_move_together_and_few_dont_spread() {
        let full = RectF { x: 10.0, y: 0.0, w: 520.0, h: 260.0 };
        let (x, step) = row(full, 14);
        assert!(step > 28.0 && step < TAB_SIZE && x >= 10.0 + SIDE);
        assert_eq!(row(full, 4).1, TAB_SIZE + TAB_GAP);
    }

    #[test]
    fn one_wheel_notch_moves_one_tab_and_stops_at_the_ends() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(120), 1);
        assert_eq!(step_tab(0, 5, 1), 1);
        assert_eq!(step_tab(4, 5, 1), 4);
        assert_eq!(step_tab(0, 5, -1), 0);
        assert_eq!(step_tab(3, 5, -1), 2);
    }

    #[test]
    fn a_touchpad_swipe_moves_as_far_as_the_fingers_go() {
        let mut w = TabWheel::default();
        // 750 in small steps: six tabs, as six wheel notches would.
        let moved: i32 = (0..30).map(|_| w.turn(-25)).sum();
        assert_eq!(moved, -6);
        // Turning back starts afresh, without the rest of the last swipe.
        let back: i32 = (0..10).map(|_| w.turn(25)).sum();
        assert_eq!(back, 2);
    }

    #[test]
    fn a_fast_wheel_spin_moves_one_tab_per_notch() {
        let mut w = TabWheel::default();
        let moved: i32 = (0..5).map(|_| w.turn(120)).sum();
        assert_eq!(moved, 5);
        // Windows may join a fast spin's notches into one message.
        assert_eq!(w.turn(360), 3);
        assert_eq!(w.turn(-120), -1);
        // A wheel notch right after a touchpad swipe still counts.
        let mut w = TabWheel::default();
        let _: i32 = (0..8).map(|_| w.turn(25)).sum();
        assert_eq!(w.turn(120), 1);
    }

    #[test]
    fn a_small_nudge_moves_no_tab() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(40) + w.turn(40), 0);
    }
}
