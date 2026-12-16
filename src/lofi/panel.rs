//! The Lofi tab: playback controls, mood, ambience layers, and volume.
//!
//! Nothing starts until the user presses Play. Closing the tab or the island
//! keeps playback going; pausing closes the audio device; stopping ends the
//! audio thread and leaves Windows' media controls.

use super::audio::LofiPlayer;
use super::smtc::LofiSmtc;
use super::{
    ALL_MOODS, LofiEvent, MediaCmd, TuneInfo, gain_to_volume, mood_label, time_seed, tune_summary,
    volume_to_gain,
};
use crate::config::{LofiCfg, LofiMood, Rgba};
use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::settings::edit::{save_key, toml_string};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const CARD_RADIUS: f32 = 16.0;
const PILL_RADIUS: f32 = 12.0;
const COL_GAP: f32 = 14.0;
const TOGGLE_GAP: f32 = 8.0;

const INK: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);
const WARN: Rgba = Rgba(0xFF, 0x8A, 0x7A, 0xFF);

const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_STOP: char = '\u{E71A}';
const GLYPH_HEADPHONES: char = '\u{E7F6}';
const GLYPH_CRACKLE: char = '\u{E93C}';
const GLYPH_RAIN: char = '\u{E753}';

const ERR_DEVICE_LOST: &str = k!("Audio device lost. Press play to retry.");

#[derive(Clone, Debug, PartialEq)]
pub enum LofiAction {
    PlayPause,
    Next,
    Stop,
    Mood(LofiMood),
    ToggleCrackle,
    ToggleRain,
    /// Drag region for the Lofi volume slider.
    VolumeBar,
    /// Slider fraction `0..=1`; `done` saves to `config.toml`.
    SetVolume(f32, bool),
    ToggleMute,
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    left: RectF,
    right: RectF,
    mood_label: RectF,
    mood_bar: RectF,
    ambience_label: RectF,
    crackle: RectF,
    rain: RectF,
    vol_label: RectF,
    vol_icon: RectF,
    vol_bar: RectF,
    stop_btn: RectF,
    play_btn: RectF,
    next_btn: RectF,
}

fn layout(area: RectF) -> Layout {
    let left_w = (area.w * 0.37).round().clamp(166.0, 188.0);
    let left = RectF { w: left_w, ..area };
    let right_x = left.x + left.w + COL_GAP;
    let right = RectF { x: right_x, w: (area.x + area.w - right_x).max(0.0), ..area };

    let mood_label = RectF { y: right.y + 4.0, h: 16.0, ..right };
    let mood_bar = RectF { y: right.y + 24.0, h: 34.0, ..right };

    let ambience_label = RectF { y: right.y + 72.0, h: 16.0, ..right };
    let toggle_w = ((right.w - TOGGLE_GAP) / 2.0).max(0.0);
    let crackle = RectF { x: right.x, y: right.y + 92.0, w: toggle_w, h: 38.0 };
    let rain = RectF { x: right.x + toggle_w + TOGGLE_GAP, y: right.y + 92.0, w: toggle_w, h: 38.0 };

    let vol_label = RectF { y: right.y + 144.0, h: 16.0, ..right };
    let vol_cy = right.y + 178.0;
    let vol_icon = RectF { x: right.x, y: vol_cy - 11.0, w: 22.0, h: 22.0 };
    let bar_x = vol_icon.x + vol_icon.w + 8.0;
    let vol_bar = RectF { x: bar_x, y: vol_cy - 6.0, w: (right.x + right.w - bar_x).max(0.0), h: 12.0 };

    let cx = left.x + left.w / 2.0;
    let btn_cy = left.y + left.h - 32.0;
    let play_btn = RectF { x: cx - 19.0, y: btn_cy - 19.0, w: 38.0, h: 38.0 };
    let stop_btn = RectF { x: cx - 46.0 - 15.0, y: btn_cy - 15.0, w: 30.0, h: 30.0 };
    let next_btn = RectF { x: cx + 46.0 - 15.0, y: btn_cy - 15.0, w: 30.0, h: 30.0 };

    Layout {
        left,
        right,
        mood_label,
        mood_bar,
        ambience_label,
        crackle,
        rain,
        vol_label,
        vol_icon,
        vol_bar,
        stop_btn,
        play_btn,
        next_btn,
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

pub struct LofiPanel {
    player: Option<LofiPlayer>,
    smtc: Option<LofiSmtc>,
    playing: bool,
    mood: LofiMood,
    volume: u32,
    before_mute: u32,
    crackle: bool,
    rain: bool,
    tune: Option<TuneInfo>,
    error: Option<&'static str>,
}

impl Default for LofiPanel {
    fn default() -> Self {
        let d = LofiCfg::default();
        Self {
            player: None,
            smtc: None,
            playing: false,
            mood: d.mood,
            volume: d.volume,
            before_mute: d.volume.max(25),
            crackle: d.crackle,
            rain: d.rain,
            tune: None,
            error: None,
        }
    }
}

impl LofiPanel {
    pub fn new() -> Self {
        Self::default()
    }

    /// True once playback has been started (playing or paused) and not stopped.
    pub fn has_audio_thread(&self) -> bool {
        self.player.is_some()
    }

    fn current_cfg(&self) -> LofiCfg {
        LofiCfg {
            mood: self.mood,
            volume: self.volume,
            crackle: self.crackle,
            rain: self.rain,
        }
    }

    fn sync_from_config(&mut self, cfg: &LofiCfg) -> bool {
        let mut changed = false;
        let vol = cfg.volume.min(100);
        if self.mood != cfg.mood {
            self.mood = cfg.mood;
            if let Some(p) = &self.player {
                p.set_mood(self.mood);
            }
            changed = true;
        }
        if self.volume != vol {
            self.volume = vol;
            if vol > 0 {
                self.before_mute = vol;
            }
            if let Some(p) = &self.player {
                p.set_volume(vol);
            }
            changed = true;
        }
        if self.crackle != cfg.crackle {
            self.crackle = cfg.crackle;
            if let Some(p) = &self.player {
                p.set_crackle(self.crackle);
            }
            changed = true;
        }
        if self.rain != cfg.rain {
            self.rain = cfg.rain;
            if let Some(p) = &self.player {
                p.set_rain(self.rain);
            }
            changed = true;
        }
        if changed {
            self.sync_smtc();
        }
        changed
    }

    fn sync_smtc(&self) {
        if let Some(smtc) = &self.smtc {
            smtc.set_state(self.playing, self.mood, self.tune.as_ref());
        }
    }

    fn start_or_resume(&mut self, ctx: &Ctx) {
        self.error = None;
        if let Some(player) = &self.player {
            player.play();
            self.playing = true;
            self.sync_smtc();
            return;
        }
        let cfg = self.current_cfg();
        let Some(player) = LofiPlayer::start(&cfg, time_seed(), ctx.tx.clone()) else {
            self.error = Some(ERR_DEVICE_LOST);
            self.playing = false;
            return;
        };
        self.player = Some(player);
        self.playing = true;
        if self.smtc.is_none() {
            self.smtc = LofiSmtc::new(ctx.hwnd, ctx.tx.clone());
        }
        self.sync_smtc();
    }

    fn toggle_play_pause(&mut self, ctx: &Ctx) {
        if self.playing {
            self.pause();
        } else {
            // If the tab was never opened, pick up [lofi] settings before starting.
            if self.player.is_none() {
                self.sync_from_config(&ctx.cfg.lofi);
            }
            self.start_or_resume(ctx);
        }
    }

    fn pause(&mut self) {
        if let Some(player) = &self.player {
            player.pause();
            self.playing = false;
            self.sync_smtc();
        }
    }

    fn stop(&mut self) {
        self.smtc = None;
        self.player = None;
        self.playing = false;
        self.tune = None;
        self.error = None;
    }

    fn save(key: &str, value: &str) {
        if let Err(e) = save_key("lofi", key, value) {
            log::debug(&format!("lofi: save {key} failed: {e}"));
        }
    }

    fn draw_card(&self, p: &mut Painter, l: &Layout, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let active = self.player.is_some() || self.tune.is_some();
        let card = l.left;
        p.round_rect(card, CARD_RADIUS, faint(theme.text, 0x10));

        // Emblem: soft vinyl / headphone badge at the top of the card.
        let cx = card.x + card.w / 2.0;
        let cy = card.y + 42.0;
        if self.playing {
            p.glow(cx, cy, 38.0, faint(theme.accent, 0x44));
        }
        p.circle(cx, cy, 24.0, faint(theme.text, if self.playing { 0x1C } else { 0x12 }));
        p.round_rect_stroke(
            RectF { x: cx - 24.0, y: cy - 24.0, w: 48.0, h: 48.0 },
            24.0,
            1.2,
            if self.playing { faint(theme.accent, 0x90) } else { faint(theme.text, 0x20) },
        );
        let emblem = RectF { x: cx - 20.0, y: cy - 20.0, w: 40.0, h: 40.0 };
        p.icon(GLYPH_HEADPHONES, emblem, 18.0, if self.playing { theme.accent } else { theme.subtext });

        // Primary heading and tune/status line.
        let heading = if self.playing {
            tr(mood_label(self.mood))
        } else if active || self.error.is_some() {
            tr("Paused")
        } else {
            tr("Lofi")
        };
        let title_r = RectF { x: card.x + 10.0, y: card.y + 76.0, w: card.w - 20.0, h: 20.0 };
        p.text(
            heading,
            title_r,
            &TextStyle { size: 14.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() },
        );

        let sub_r = RectF { x: card.x + 10.0, y: card.y + 98.0, w: card.w - 20.0, h: 34.0 };
        if let Some(err) = self.error {
            p.text(
                tr(err),
                sub_r,
                &TextStyle {
                    size: 11.0,
                    weight: 400,
                    color: WARN,
                    align: Align::Center,
                    ellipsis: false,
                    mono: false,
                },
            );
        } else {
            let sub = match &self.tune {
                Some(t) => tune_summary(t),
                None => tr("Press play to start").to_string(),
            };
            p.text(
                &sub,
                sub_r,
                &TextStyle { size: 11.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() },
            );
        }

        // Transport buttons: Stop, Play/Pause, Next.
        let stop_bg = faint(theme.text, if active { 0x18 } else { 0x0A });
        let stop_fg = if active { theme.text } else { faint(theme.subtext, 0x55) };
        p.round_rect(l.stop_btn, l.stop_btn.h / 2.0, stop_bg);
        p.icon(GLYPH_STOP, l.stop_btn, 10.0, stop_fg);
        if active {
            hits.push(HitRegion { rect: l.stop_btn, action: Action::Lofi(LofiAction::Stop), drag: false });
        }

        let play_bg = if self.playing { theme.accent } else { faint(theme.text, 0x22) };
        let play_fg = if self.playing { INK } else { theme.text };
        p.round_rect(l.play_btn, l.play_btn.h / 2.0, play_bg);
        p.icon(if self.playing { GLYPH_PAUSE } else { GLYPH_PLAY }, l.play_btn, 14.0, play_fg);
        hits.push(HitRegion { rect: l.play_btn, action: Action::Lofi(LofiAction::PlayPause), drag: false });

        let next_bg = faint(theme.text, if active { 0x18 } else { 0x0A });
        let next_fg = if active { theme.text } else { faint(theme.subtext, 0x55) };
        p.round_rect(l.next_btn, l.next_btn.h / 2.0, next_bg);
        p.icon(GLYPH_NEXT, l.next_btn, 12.0, next_fg);
        if active {
            hits.push(HitRegion { rect: l.next_btn, action: Action::Lofi(LofiAction::Next), drag: false });
        }
    }

    fn draw_controls(&self, p: &mut Painter, l: &Layout, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let label_st = TextStyle { size: 11.0, weight: 600, color: theme.subtext, ..TextStyle::default() };

        // Mood segmented control.
        p.text(tr("Mood"), l.mood_label, &label_st);
        p.round_rect(l.mood_bar, l.mood_bar.h / 2.0, faint(theme.text, 0x12));
        let seg_w = l.mood_bar.w / ALL_MOODS.len() as f32;
        for (i, mood) in ALL_MOODS.into_iter().enumerate() {
            let seg = RectF { x: l.mood_bar.x + i as f32 * seg_w, w: seg_w, ..l.mood_bar };
            let on = self.mood == mood;
            if on {
                let pill = seg.inset(2.0);
                p.round_rect(pill, pill.h / 2.0, faint(theme.accent, 0x42));
            }
            p.text(
                tr(mood_label(mood)),
                seg,
                &TextStyle {
                    size: 12.0,
                    weight: if on { 600 } else { 400 },
                    color: if on { theme.text } else { theme.subtext },
                    align: Align::Center,
                    ..TextStyle::default()
                },
            );
            hits.push(HitRegion { rect: seg, action: Action::Lofi(LofiAction::Mood(mood)), drag: false });
        }

        // Ambience layer toggles.
        p.text(tr("Ambience"), l.ambience_label, &label_st);
        for (rect, glyph, label, on, act) in [
            (l.crackle, GLYPH_CRACKLE, tr("Vinyl crackle"), self.crackle, LofiAction::ToggleCrackle),
            (l.rain, GLYPH_RAIN, tr("Rain"), self.rain, LofiAction::ToggleRain),
        ] {
            p.round_rect(rect, PILL_RADIUS, if on { faint(theme.accent, 0x36) } else { faint(theme.text, 0x12) });
            if on {
                p.round_rect_stroke(rect, PILL_RADIUS, 1.0, faint(theme.accent, 0x70));
            }
            p.icon(
                glyph,
                RectF { x: rect.x + 10.0, w: 18.0, ..rect },
                13.0,
                if on { theme.accent } else { theme.subtext },
            );
            p.text(
                label,
                RectF { x: rect.x + 32.0, w: (rect.w - 48.0).max(0.0), ..rect },
                &TextStyle {
                    size: 12.0,
                    weight: if on { 600 } else { 400 },
                    color: if on { theme.text } else { theme.subtext },
                    ..TextStyle::default()
                },
            );
            let dot_c = if on { theme.accent } else { faint(theme.text, 0x26) };
            p.circle(rect.x + rect.w - 11.0, rect.y + rect.h / 2.0, 3.0, dot_c);
            hits.push(HitRegion { rect, action: Action::Lofi(act), drag: false });
        }

        // Volume row.
        p.text(tr("Volume"), l.vol_label, &label_st);
        let pct_text = format!("{}%", self.volume.min(100));
        p.text(
            &pct_text,
            l.vol_label,
            &TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, mono: true, ..TextStyle::default() },
        );
        let level = volume_to_gain(self.volume);
        let muted = self.volume == 0;
        p.icon(
            crate::controls::panel::volume_glyph(level, muted),
            l.vol_icon,
            13.0,
            if muted { theme.subtext } else { theme.text },
        );
        hits.push(HitRegion { rect: l.vol_icon, action: Action::Lofi(LofiAction::ToggleMute), drag: false });
        p.slider(l.vol_bar, level, if muted { theme.subtext } else { theme.accent });
        hits.push(HitRegion {
            rect: RectF { y: l.vol_bar.y - 6.0, h: l.vol_bar.h + 12.0, ..l.vol_bar },
            action: Action::Lofi(LofiAction::VolumeBar),
            drag: true,
        });
    }
}

impl Panel for LofiPanel {
    fn id(&self) -> PanelId {
        PanelId::Lofi
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.sync_from_config(&ctx.cfg.lofi);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        // Playback keeps going after the tab or island closes.
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let l = layout(area);
        self.draw_card(p, &l, hits);
        self.draw_controls(p, &l, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Lofi(a) = a else { return false };
        match *a {
            LofiAction::PlayPause => self.toggle_play_pause(ctx),
            LofiAction::Next => {
                if let Some(p) = &self.player {
                    p.next_tune();
                }
            }
            LofiAction::Stop => self.stop(),
            LofiAction::Mood(mood) => {
                if self.mood != mood {
                    self.mood = mood;
                    if let Some(p) = &self.player {
                        p.set_mood(mood);
                    }
                    self.sync_smtc();
                    Self::save("mood", &toml_string(mood.name()));
                }
            }
            LofiAction::ToggleCrackle => {
                self.crackle = !self.crackle;
                if let Some(p) = &self.player {
                    p.set_crackle(self.crackle);
                }
                Self::save("crackle", if self.crackle { "true" } else { "false" });
            }
            LofiAction::ToggleRain => {
                self.rain = !self.rain;
                if let Some(p) = &self.player {
                    p.set_rain(self.rain);
                }
                Self::save("rain", if self.rain { "true" } else { "false" });
            }
            LofiAction::VolumeBar => return false,
            LofiAction::SetVolume(frac, done) => {
                let pct = gain_to_volume(frac);
                self.volume = pct;
                if pct > 0 {
                    self.before_mute = pct;
                }
                if let Some(p) = &self.player {
                    p.set_volume(pct);
                }
                if done {
                    Self::save("volume", &pct.to_string());
                }
            }
            LofiAction::ToggleMute => {
                if self.volume > 0 {
                    self.before_mute = self.volume;
                    self.volume = 0;
                } else {
                    self.volume = self.before_mute.max(25);
                }
                if let Some(p) = &self.player {
                    p.set_volume(self.volume);
                }
                Self::save("volume", &self.volume.to_string());
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::ConfigChanged => self.sync_from_config(&ctx.cfg.lofi),
            AppEvent::Lofi(ev) => match ev {
                LofiEvent::Tune(info) => {
                    self.tune = Some(*info);
                    self.sync_smtc();
                    true
                }
                LofiEvent::DeviceLost => {
                    self.playing = false;
                    self.error = Some(ERR_DEVICE_LOST);
                    self.sync_smtc();
                    true
                }
                LofiEvent::MediaKey(cmd) => {
                    match cmd {
                        MediaCmd::Play => self.start_or_resume(ctx),
                        MediaCmd::Pause => self.pause(),
                        MediaCmd::Next => {
                            if let Some(p) = &self.player {
                                p.next_tune();
                            }
                        }
                        MediaCmd::Stop => self.stop(),
                    }
                    true
                }
                LofiEvent::TogglePlayPause => {
                    self.toggle_play_pause(ctx);
                    true
                }
            },
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_panel_starts_no_thread_and_is_not_playing() {
        let p = LofiPanel::new();
        assert!(!p.has_audio_thread());
        assert!(!p.playing);
        assert!(p.smtc.is_none());
        assert!(p.tune.is_none());
    }

    #[test]
    fn layout_stays_inside_area_at_usual_and_narrow_widths() {
        for w in [464.0, 504.0, 620.0] {
            let area = RectF { x: 16.0, y: 46.0, w, h: 198.0 };
            let l = layout(area);
            let inside = |r: RectF| {
                r.x >= area.x
                    && r.y >= area.y
                    && r.x + r.w <= area.x + area.w + 0.01
                    && r.y + r.h <= area.y + area.h + 0.01
                    && r.w > 0.0
                    && r.h > 0.0
            };
            for r in [
                l.left, l.right, l.mood_label, l.mood_bar, l.ambience_label, l.crackle, l.rain,
                l.vol_label, l.vol_icon, l.vol_bar, l.stop_btn, l.play_btn, l.next_btn,
            ] {
                assert!(inside(r), "rect {r:?} out of {area:?} at w={w}");
            }
            assert!(l.left.x + l.left.w < l.right.x);
            assert!(l.crackle.x + l.crackle.w < l.rain.x);
            assert!(l.stop_btn.x + l.stop_btn.w < l.play_btn.x);
            assert!(l.play_btn.x + l.play_btn.w < l.next_btn.x);
        }
    }

    #[test]
    #[ignore]
    fn picture_lofi() {
        let mut panel = LofiPanel::new();
        panel.playing = true;
        panel.mood = LofiMood::Focus;
        panel.volume = 75;
        panel.crackle = true;
        panel.rain = false;
        panel.tune = Some(TuneInfo {
            mood: LofiMood::Focus,
            key_pc: 2,
            is_minor: true,
            bpm: 74.0,
            tune_index: 1,
        });
        crate::ui::painter::shot::tab(PanelId::Lofi, |p, area, hits| panel.draw(p, area, hits));
    }
}
