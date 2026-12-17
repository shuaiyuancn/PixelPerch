//! The Listen tab: state indicator, Pause / Pause until 8:00 tomorrow,
//! microphone & speaker device pickers, Open transcripts folder, and today's
//! live transcript lines.
//!
//! While `[listen] enabled` is true, background capture starts when the app
//! starts (even while this tab is closed) and stops on Drop or when switched off.

use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

#[cfg(not(feature = "store"))]
use super::capture::{self, CaptureWorker};
use super::gemini;
use super::transcript::{self, TranscriptLine};
use super::{AudioDevice, DeviceKind, ListenEvent, ListenStatus, PauseMode, pinned_is_unplugged, resolve_selected_device};
use crate::config::{ListenCfg, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::settings::edit::{save_key, toml_string};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const CARD_RADIUS: f32 = 14.0;
const BTN_RADIUS: f32 = 9.0;
const COL_GAP: f32 = 12.0;
const WHEEL_STEP: f32 = 34.0;

const INK: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);
const GREEN: Rgba = Rgba(0x52, 0xD1, 0x7A, 0xFF);
const AMBER: Rgba = Rgba(0xFF, 0xB3, 0x40, 0xFF);
const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);
const OTHERS_COLOR: Rgba = Rgba(0x8E, 0xB8, 0xFF, 0xFF);

const GLYPH_MIC: char = '\u{E720}';
const GLYPH_MIC_OFF: char = '\u{EC54}';
const GLYPH_SPEAKER: char = '\u{E767}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_MOON: char = '\u{E708}';
const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_CHEVRON: char = '\u{E76C}';
const GLYPH_BACK: char = '\u{E72B}';
const GLYPH_CHECK: char = '\u{E73E}';
const GLYPH_KEY: char = '\u{E8D7}';

#[derive(Clone, Debug, PartialEq)]
pub enum ListenAction {
    ToggleEnabled,
    TogglePause,
    PauseUntil8am,
    OpenPicker(DeviceKind),
    ClosePicker,
    /// `""` selects the Windows system default.
    SelectDevice(DeviceKind, String),
    OpenFolder,
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    left: RectF,
    right: RectF,
    state_row: RectF,
    toggle_btn: RectF,
    pause_btn: RectF,
    until_btn: RectF,
    mic_row: RectF,
    spk_row: RectF,
    folder_btn: RectF,
    right_head: RectF,
    right_body: RectF,
}

fn layout(area: RectF) -> Layout {
    let left_w = (area.w * 0.39).round().clamp(182.0, 198.0);
    let left = RectF { w: left_w, ..area };
    let right_x = left.x + left.w + COL_GAP;
    let right = RectF { x: right_x, w: (area.x + area.w - right_x).max(0.0), ..area };

    let pad = 10.0;
    let ix = left.x + pad;
    let iw = (left.w - 2.0 * pad).max(0.0);

    let toggle_w = 42.0;
    let state_row = RectF { x: ix, y: left.y + 10.0, w: (iw - toggle_w - 6.0).max(0.0), h: 22.0 };
    let toggle_btn = RectF { x: ix + iw - toggle_w, y: left.y + 10.0, w: toggle_w, h: 22.0 };

    let pause_btn = RectF { x: ix, y: left.y + 39.0, w: iw, h: 26.0 };
    let until_btn = RectF { x: ix, y: left.y + 70.0, w: iw, h: 24.0 };
    let mic_row = RectF { x: ix, y: left.y + 102.0, w: iw, h: 26.0 };
    let spk_row = RectF { x: ix, y: left.y + 132.0, w: iw, h: 26.0 };
    let folder_btn = RectF { x: ix, y: left.y + 164.0, w: iw, h: 24.0 };

    let right_head = RectF { x: right.x, y: right.y + 2.0, w: right.w, h: 22.0 };
    let right_body = RectF {
        x: right.x,
        y: right.y + 28.0,
        w: right.w,
        h: (right.h - 28.0).max(0.0),
    };

    Layout {
        left,
        right,
        state_row,
        toggle_btn,
        pause_btn,
        until_btn,
        mic_row,
        spk_row,
        folder_btn,
        right_head,
        right_body,
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

pub struct ListenPanel {
    cfg: ListenCfg,
    #[cfg(not(feature = "store"))]
    worker: Option<CaptureWorker>,
    status: ListenStatus,
    pause: PauseMode,
    has_key: bool,
    mics: Vec<AudioDevice>,
    speakers: Vec<AudioDevice>,
    devices_loaded: bool,
    picker: Option<DeviceKind>,
    lines: Vec<TranscriptLine>,
    today_date: String,
    scroll: f32,
    pin_bottom: bool,
    picker_scroll: f32,
    error: Option<&'static str>,
    popups: Vec<PopupKind>,
}

impl ListenPanel {
    /// Creates the panel and immediately starts background capture if `[listen] enabled`
    /// is true (unless built for the Microsoft Store).
    pub fn new(cfg: &ListenCfg, tx: EventSender) -> Self {
        let has_key = gemini::api_key().is_some();
        let initial_status = if !has_key {
            ListenStatus::NoKey
        } else if cfg.enabled {
            ListenStatus::Listening
        } else {
            ListenStatus::Off
        };
        let (y, m, d) = transcript::today_ymd();
        let today_date = format!("{y:04}-{m:02}-{d:02}");
        let mut panel = Self {
            cfg: cfg.clone(),
            #[cfg(not(feature = "store"))]
            worker: None,
            status: initial_status,
            pause: PauseMode::Active,
            has_key,
            mics: Vec::new(),
            speakers: Vec::new(),
            devices_loaded: false,
            picker: None,
            lines: Vec::new(),
            today_date,
            scroll: 0.0,
            pin_bottom: true,
            picker_scroll: 0.0,
            error: None,
            popups: Vec::new(),
        };
        panel.sync_worker(&tx);
        panel
    }

    /// Bare constructor for tests and offline pictures (touches no devices or env).
    #[cfg(test)]
    fn bare() -> Self {
        Self {
            cfg: ListenCfg::default(),
            #[cfg(not(feature = "store"))]
            worker: None,
            status: ListenStatus::Off,
            pause: PauseMode::Active,
            has_key: true,
            mics: Vec::new(),
            speakers: Vec::new(),
            devices_loaded: true,
            picker: None,
            lines: Vec::new(),
            today_date: "2026-05-10".into(),
            scroll: 0.0,
            pin_bottom: true,
            picker_scroll: 0.0,
            error: None,
            popups: Vec::new(),
        }
    }

    fn sync_worker(&mut self, tx: &EventSender) {
        self.has_key = gemini::api_key().is_some();
        if !self.has_key {
            #[cfg(not(feature = "store"))]
            {
                self.worker = None;
            }
            self.status = ListenStatus::NoKey;
            return;
        }
        if !self.cfg.enabled {
            #[cfg(not(feature = "store"))]
            {
                self.worker = None;
            }
            self.pause = PauseMode::Active;
            self.status = ListenStatus::Off;
            return;
        }
        #[cfg(not(feature = "store"))]
        {
            if let Some(w) = &self.worker {
                w.update_config(&self.cfg);
            } else {
                self.worker = CaptureWorker::start(&self.cfg, self.pause, tx.clone());
                self.status = match self.pause {
                    PauseMode::Active => ListenStatus::Listening,
                    PauseMode::Indefinite => ListenStatus::Paused,
                    PauseMode::Until(_) => ListenStatus::PausedUntil,
                };
            }
        }
        #[cfg(feature = "store")]
        {
            let _ = tx;
            self.status = ListenStatus::Off;
        }
    }

    fn no_mic(&self) -> bool {
        self.status == ListenStatus::NoMicrophone || (self.devices_loaded && self.mics.is_empty())
    }

    fn can_capture(&self) -> bool {
        self.has_key && !self.no_mic()
    }

    fn can_toggle(&self) -> bool {
        self.can_capture() || self.cfg.enabled
    }

    fn toggle_enabled(&mut self, tx: &EventSender) -> bool {
        if !self.can_toggle() {
            return false;
        }
        self.error = None;
        self.cfg.enabled = !self.cfg.enabled;
        if !self.cfg.enabled {
            self.pause = PauseMode::Active;
        }
        Self::save("enabled", if self.cfg.enabled { "true" } else { "false" });
        self.sync_worker(tx);
        true
    }

    fn is_paused(&self) -> bool {
        !matches!(self.pause, PauseMode::Active)
    }

    fn state_display(&self, theme: &crate::config::Theme) -> (&'static str, Rgba) {
        match self.status {
            ListenStatus::SpeechHeard => (tr("Speech heard"), GREEN),
            ListenStatus::Listening => (tr("Listening"), theme.accent),
            ListenStatus::Paused => (tr("Paused"), AMBER),
            ListenStatus::PausedUntil => (tr("Paused until 8:00"), AMBER),
            ListenStatus::NoKey => (tr("No API key"), AMBER),
            ListenStatus::NoMicrophone => (tr("No microphone"), theme.subtext),
            ListenStatus::MicBlocked => (tr("Mic blocked"), DANGER),
            ListenStatus::Off => (tr("Off"), theme.subtext),
        }
    }

    fn device_label(&self, kind: DeviceKind) -> String {
        let (list, pref) = match kind {
            DeviceKind::Mic => (&self.mics, self.cfg.microphone.as_str()),
            DeviceKind::Speaker => (&self.speakers, self.cfg.speaker.as_str()),
        };
        if kind == DeviceKind::Mic && self.no_mic() {
            return tr("No microphone").into();
        }
        if pref.is_empty() {
            return tr("System default").into();
        }
        if let Some(dev) = list.iter().find(|d| d.id == pref) {
            return dev.name.clone();
        }
        if let Some(def) = resolve_selected_device(list, "") {
            return def.name.clone();
        }
        tr("System default").into()
    }

    fn save(key: &str, value: &str) {
        if let Err(e) = save_key("listen", key, value) {
            log::debug(&format!("listen: save {key} failed: {e}"));
        }
    }

    fn draw_left(&self, p: &mut Painter, l: &Layout, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(l.left, CARD_RADIUS, faint(theme.text, 0x10));

        // 1. Status indicator + On/Off toggle.
        let (label, dot_color) = self.state_display(&theme);
        let dot_cy = l.state_row.y + l.state_row.h / 2.0;
        if self.status == ListenStatus::SpeechHeard {
            p.glow(l.state_row.x + 5.0, dot_cy, 9.0, faint(GREEN, 0x70));
        }
        p.circle(l.state_row.x + 4.5, dot_cy, 4.0, dot_color);
        p.text(
            label,
            RectF { x: l.state_row.x + 14.0, w: (l.state_row.w - 14.0).max(0.0), ..l.state_row },
            &TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() },
        );

        let can_toggle = self.can_toggle();
        let on = self.cfg.enabled && self.has_key && !self.no_mic();
        let pill_bg = if !can_toggle {
            faint(theme.text, 0x0C)
        } else if on {
            theme.accent
        } else {
            faint(theme.text, 0x1E)
        };
        let pill_fg = if !can_toggle {
            faint(theme.subtext, 0x66)
        } else if on {
            INK
        } else {
            theme.text
        };
        p.round_rect(l.toggle_btn, l.toggle_btn.h / 2.0, pill_bg);
        p.text(
            if on { tr("On") } else { tr("Off") },
            l.toggle_btn,
            &TextStyle { size: 10.5, weight: 700, color: pill_fg, align: Align::Center, ..TextStyle::default() },
        );
        if can_toggle {
            hits.push(HitRegion {
                rect: l.toggle_btn,
                action: Action::ListenTab(ListenAction::ToggleEnabled),
                drag: false,
            });
        }

        // 2. Pause / Resume button.
        let controls_live = self.cfg.enabled && self.can_capture();
        let paused = self.is_paused();
        let pause_bg = if !controls_live {
            faint(theme.text, 0x0A)
        } else if paused {
            theme.accent
        } else {
            faint(theme.text, 0x1A)
        };
        let pause_fg = if !controls_live {
            faint(theme.subtext, 0x55)
        } else if paused {
            INK
        } else {
            theme.text
        };
        p.round_rect(l.pause_btn, BTN_RADIUS, pause_bg);
        p.icon(
            if paused { GLYPH_PLAY } else { GLYPH_PAUSE },
            RectF { x: l.pause_btn.x + 8.0, w: 16.0, ..l.pause_btn },
            11.0,
            pause_fg,
        );
        p.text(
            if paused { tr("Resume") } else { tr("Pause") },
            RectF { x: l.pause_btn.x + 26.0, w: (l.pause_btn.w - 34.0).max(0.0), ..l.pause_btn },
            &TextStyle { size: 11.5, weight: 600, color: pause_fg, ..TextStyle::default() },
        );
        if controls_live {
            hits.push(HitRegion {
                rect: l.pause_btn,
                action: Action::ListenTab(ListenAction::TogglePause),
                drag: false,
            });
        }

        // 3. Pause until 8:00 tomorrow button.
        let until_on = matches!(self.pause, PauseMode::Until(_));
        let until_bg = if !controls_live {
            faint(theme.text, 0x0A)
        } else if until_on {
            faint(AMBER, 0x36)
        } else {
            faint(theme.text, 0x12)
        };
        let until_fg = if !controls_live {
            faint(theme.subtext, 0x55)
        } else if until_on {
            AMBER
        } else {
            theme.subtext
        };
        p.round_rect(l.until_btn, BTN_RADIUS, until_bg);
        if until_on && controls_live {
            p.round_rect_stroke(l.until_btn, BTN_RADIUS, 1.0, faint(AMBER, 0x80));
        }
        p.icon(
            GLYPH_MOON,
            RectF { x: l.until_btn.x + 8.0, w: 14.0, ..l.until_btn },
            10.5,
            until_fg,
        );
        p.text(
            tr("Pause until 8:00 tomorrow"),
            RectF { x: l.until_btn.x + 24.0, w: (l.until_btn.w - 30.0).max(0.0), ..l.until_btn },
            &TextStyle { size: 10.5, weight: if until_on { 600 } else { 400 }, color: until_fg, ..TextStyle::default() },
        );
        if controls_live {
            hits.push(HitRegion {
                rect: l.until_btn,
                action: Action::ListenTab(ListenAction::PauseUntil8am),
                drag: false,
            });
        }

        // 4. Mic & Speaker device pickers.
        for (kind, rect, glyph, disabled) in [
            (DeviceKind::Mic, l.mic_row, if self.no_mic() { GLYPH_MIC_OFF } else { GLYPH_MIC }, self.no_mic()),
            (DeviceKind::Speaker, l.spk_row, GLYPH_SPEAKER, false),
        ] {
            let active = self.picker == Some(kind);
            let bg = if disabled {
                faint(theme.text, 0x0A)
            } else if active {
                faint(theme.accent, 0x30)
            } else {
                faint(theme.text, 0x12)
            };
            let fg = if disabled {
                faint(theme.subtext, 0x55)
            } else if active {
                theme.text
            } else {
                theme.subtext
            };
            p.round_rect(rect, BTN_RADIUS, bg);
            if active && !disabled {
                p.round_rect_stroke(rect, BTN_RADIUS, 1.0, faint(theme.accent, 0x70));
            }
            p.icon(glyph, RectF { x: rect.x + 7.0, w: 16.0, ..rect }, 11.5, if active { theme.accent } else { fg });
            let name = self.device_label(kind);
            p.text(
                &name,
                RectF { x: rect.x + 25.0, w: (rect.w - 41.0).max(0.0), ..rect },
                &TextStyle { size: 11.0, color: if disabled { fg } else { theme.text }, ..TextStyle::default() },
            );
            if !disabled {
                p.icon(GLYPH_CHEVRON, RectF { x: rect.x + rect.w - 16.0, w: 14.0, ..rect }, 9.0, theme.subtext);
                let act = if active { ListenAction::ClosePicker } else { ListenAction::OpenPicker(kind) };
                hits.push(HitRegion { rect, action: Action::ListenTab(act), drag: false });
            }
        }

        // 5. Open transcripts folder.
        p.round_rect(l.folder_btn, BTN_RADIUS, faint(theme.text, 0x12));
        p.icon(
            GLYPH_FOLDER,
            RectF { x: l.folder_btn.x + 8.0, w: 15.0, ..l.folder_btn },
            11.0,
            theme.subtext,
        );
        p.text(
            tr("Open transcripts folder"),
            RectF { x: l.folder_btn.x + 25.0, w: (l.folder_btn.w - 31.0).max(0.0), ..l.folder_btn },
            &TextStyle { size: 10.5, weight: 500, color: theme.text, ..TextStyle::default() },
        );
        hits.push(HitRegion {
            rect: l.folder_btn,
            action: Action::ListenTab(ListenAction::OpenFolder),
            drag: false,
        });
    }

    fn draw_picker(&mut self, p: &mut Painter, l: &Layout, kind: DeviceKind, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let back = RectF { x: l.right_head.x, y: l.right_head.y, w: 22.0, h: l.right_head.h };
        p.round_rect(back, 6.0, faint(theme.text, 0x16));
        p.icon(GLYPH_BACK, back, 10.0, theme.text);
        hits.push(HitRegion { rect: back, action: Action::ListenTab(ListenAction::ClosePicker), drag: false });

        let title = match kind {
            DeviceKind::Mic => tr("Microphone"),
            DeviceKind::Speaker => tr("Speaker"),
        };
        p.text(
            title,
            RectF { x: back.x + back.w + 8.0, w: (l.right_head.w - back.w - 8.0).max(0.0), ..l.right_head },
            &TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() },
        );

        let (devices, preferred) = match kind {
            DeviceKind::Mic => (self.mics.clone(), self.cfg.microphone.clone()),
            DeviceKind::Speaker => (self.speakers.clone(), self.cfg.speaker.clone()),
        };
        let unplugged = pinned_is_unplugged(&devices, &preferred);
        let mut body = l.right_body;
        if unplugged {
            let note = RectF { h: 18.0, ..body };
            p.text(
                tr("Pinned device unplugged; using system default."),
                note,
                &TextStyle { size: 10.5, color: AMBER, ..TextStyle::default() },
            );
            body = RectF { y: body.y + 20.0, h: (body.h - 20.0).max(0.0), ..body };
        }

        let row_h = 28.0;
        let row_gap = 4.0;
        let count = 1 + devices.len();
        let total_h = count as f32 * (row_h + row_gap) - row_gap;
        self.picker_scroll = self.picker_scroll.min((total_h - body.h).max(0.0)).max(0.0);

        p.push_clip(body);
        for i in 0..count {
            let r = RectF { x: body.x, y: body.y + i as f32 * (row_h + row_gap) - self.picker_scroll, w: body.w, h: row_h };
            if r.y + r.h <= body.y || r.y >= body.y + body.h {
                continue;
            }
            let (id, label, selected) = if i == 0 {
                (String::new(), tr("System default").to_string(), preferred.is_empty())
            } else {
                let d = &devices[i - 1];
                (d.id.clone(), d.name.clone(), preferred == d.id)
            };
            p.round_rect(r, 8.0, if selected { faint(theme.accent, 0x34) } else { faint(theme.text, 0x10) });
            if selected {
                p.icon(GLYPH_CHECK, RectF { x: r.x + r.w - 22.0, w: 16.0, ..r }, 11.0, theme.accent);
            }
            let text_w = (r.w - if selected { 34.0 } else { 18.0 }).max(0.0);
            p.text(
                &label,
                RectF { x: r.x + 10.0, w: text_w, ..r },
                &TextStyle { size: 11.5, weight: if selected { 600 } else { 400 }, color: theme.text, ..TextStyle::default() },
            );
            let top = r.y.max(body.y);
            let seen = RectF { y: top, h: (r.y + r.h).min(body.y + body.h) - top, ..r };
            hits.push(HitRegion {
                rect: seen,
                action: Action::ListenTab(ListenAction::SelectDevice(kind, id)),
                drag: false,
            });
        }
        p.pop_clip();
    }

    fn draw_transcript(&mut self, p: &mut Painter, l: &Layout) {
        let theme = p.theme.clone();
        p.text(
            tr("Today's transcript"),
            l.right_head,
            &TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() },
        );
        p.text(
            &self.today_date,
            l.right_head,
            &TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, mono: true, ..TextStyle::default() },
        );

        let mut body = l.right_body;
        let notice = self.active_notice();
        if let Some((msg, color)) = notice
            && !self.lines.is_empty()
        {
            let banner = RectF { h: 20.0, ..body };
            p.round_rect(banner, 6.0, faint(color, 0x26));
            p.text(
                msg,
                RectF { x: banner.x + 8.0, w: (banner.w - 16.0).max(0.0), ..banner },
                &TextStyle { size: 10.5, color, ..TextStyle::default() },
            );
            body = RectF { y: body.y + 24.0, h: (body.h - 24.0).max(0.0), ..body };
        }

        if self.lines.is_empty() {
            self.draw_empty_state(p, body);
            return;
        }

        let body_st = TextStyle { size: 11.5, color: theme.text, ellipsis: false, ..TextStyle::default() };
        let text_w = (body.w - 16.0).max(40.0);
        let row_gap = 5.0;

        // Measure wrapped text height for every line so long lines wrap cleanly without overlap.
        let mut measured = Vec::with_capacity(self.lines.len());
        let mut total_h = 0.0f32;
        for line in &self.lines {
            let layout_opt = p.lines(&line.text, text_w, &body_st);
            let mut m = DWRITE_TEXT_METRICS::default();
            let text_h = match &layout_opt {
                Some(dl) if unsafe { dl.GetMetrics(&mut m) }.is_ok() => m.height.ceil().max(15.0),
                _ => 15.0,
            };
            let h = 14.0 + text_h + 9.0;
            total_h += h;
            measured.push((layout_opt, h));
        }
        if self.lines.len() > 1 {
            total_h += row_gap * (self.lines.len() - 1) as f32;
        }

        let max_scroll = (total_h - body.h).max(0.0);
        if self.pin_bottom {
            self.scroll = max_scroll;
        } else {
            self.scroll = self.scroll.clamp(0.0, max_scroll);
        }

        p.push_clip(body);
        let mut y = body.y - self.scroll;
        for (line, (layout_opt, h)) in self.lines.iter().zip(measured.into_iter()) {
            let r = RectF { x: body.x, y, w: body.w, h };
            y += h + row_gap;
            if r.y + r.h <= body.y || r.y >= body.y + body.h {
                continue;
            }
            p.round_rect(r, 9.0, faint(theme.text, 0x0E));
            let spk_color = speaker_color(&line.speaker, theme.accent, theme.subtext);
            let spk_label = if line.speaker.is_empty() { tr("Transcript") } else { line.speaker.as_str() };
            let meta = RectF { x: r.x + 8.0, y: r.y + 3.0, w: (r.w - 16.0).max(0.0), h: 15.0 };
            let short_time = short_hhmm(&line.time);
            let time_st = TextStyle { size: 10.0, color: theme.subtext, align: Align::Right, mono: true, ..TextStyle::default() };
            let tw = if short_time.is_empty() { 0.0 } else { p.text_width(short_time, &time_st).ceil() + 6.0 };
            p.text(
                spk_label,
                RectF { w: (meta.w - tw).max(0.0), ..meta },
                &TextStyle { size: 10.5, weight: 600, color: spk_color, ..TextStyle::default() },
            );
            if !short_time.is_empty() {
                p.text(short_time, meta, &time_st);
            }
            if let Some(dl) = &layout_opt {
                p.draw_lines(dl, r.x + 8.0, r.y + 18.0, theme.text);
            } else {
                p.text(&line.text, RectF { x: r.x + 8.0, y: r.y + 18.0, w: text_w, h: h - 22.0 }, &body_st);
            }
        }
        p.pop_clip();
    }

    fn active_notice(&self) -> Option<(&'static str, Rgba)> {
        if !self.has_key {
            return Some((tr("Set GEMINI_API_KEY in your environment to transcribe."), AMBER));
        }
        if self.status == ListenStatus::MicBlocked {
            return Some((tr("Microphone access is blocked in Windows Privacy settings."), DANGER));
        }
        if self.no_mic() {
            return Some((tr("Connect a microphone to start transcribing."), AMBER));
        }
        self.error.map(|e| (tr(e), DANGER))
    }

    fn draw_empty_state(&self, p: &mut Painter, body: RectF) {
        let theme = p.theme.clone();
        let (glyph, title, detail, color) = if !self.has_key {
            (
                GLYPH_KEY,
                tr("GEMINI_API_KEY is not set"),
                tr("Set the GEMINI_API_KEY environment variable to start transcribing."),
                AMBER,
            )
        } else if self.status == ListenStatus::MicBlocked {
            (
                GLYPH_MIC_OFF,
                tr("Microphone blocked"),
                tr("Microphone access is blocked in Windows Privacy settings."),
                DANGER,
            )
        } else if self.no_mic() {
            (
                GLYPH_MIC_OFF,
                tr("No microphone found"),
                tr("Connect a microphone to start transcribing."),
                theme.subtext,
            )
        } else if !self.cfg.enabled {
            (
                GLYPH_MIC,
                tr("Listening is off"),
                tr("Switch it on to transcribe your mic and speakers."),
                theme.subtext,
            )
        } else {
            (
                GLYPH_MIC,
                tr("No transcript lines yet today"),
                tr("Speech will appear here as it is transcribed."),
                theme.accent,
            )
        };

        let mid = body.y + body.h / 2.0;
        p.icon(glyph, RectF { y: mid - 46.0, h: 26.0, ..body }, 20.0, color);
        p.text(
            title,
            RectF { x: body.x + 8.0, y: mid - 14.0, w: (body.w - 16.0).max(0.0), h: 18.0 },
            &TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() },
        );
        let detail_st = TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ellipsis: false, ..TextStyle::default() };
        p.text(
            detail,
            RectF { x: body.x + 12.0, y: mid + 6.0, w: (body.w - 24.0).max(0.0), h: 36.0 },
            &detail_st,
        );
    }
}

fn speaker_color(speaker: &str, accent: Rgba, subtext: Rgba) -> Rgba {
    if speaker == "Me" {
        accent
    } else if speaker.starts_with("Others") {
        OTHERS_COLOR
    } else if speaker.starts_with("Speaker ") {
        AMBER
    } else {
        subtext
    }
}

fn short_hhmm(time: &str) -> &str {
    if time.len() >= 5 && time.as_bytes()[2] == b':' {
        &time[..5]
    } else {
        time
    }
}

/// Chooses the `(glyph, detail)` for the Listen hotkey popup after a toggle attempt.
fn hotkey_popup(toggled: bool, enabled: bool, has_key: bool, no_mic: bool) -> (char, &'static str) {
    if toggled && !enabled {
        return (GLYPH_MIC_OFF, "Off");
    }
    if !has_key {
        return (GLYPH_MIC_OFF, "No API key");
    }
    if no_mic {
        return (GLYPH_MIC_OFF, "No microphone");
    }
    if enabled {
        (GLYPH_MIC, "On")
    } else {
        (GLYPH_MIC_OFF, "Off")
    }
}

impl Panel for ListenPanel {
    fn id(&self) -> PanelId {
        PanelId::Listen
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.cfg = ctx.cfg.listen.clone();
        self.picker = None;
        self.picker_scroll = 0.0;
        self.pin_bottom = true;
        let (y, m, d) = transcript::today_ymd();
        self.today_date = format!("{y:04}-{m:02}-{d:02}");
        self.lines = transcript::read_today_lines(&transcript::transcripts_dir());
        self.sync_worker(ctx.tx);
        #[cfg(not(feature = "store"))]
        capture::fetch_devices_async(ctx.tx.clone());
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        // Capture keeps running in the background while `[listen] enabled` is true.
        self.picker = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let l = layout(area);
        self.draw_left(p, &l, hits);
        if let Some(kind) = self.picker {
            self.draw_picker(p, &l, kind, hits);
        } else {
            self.draw_transcript(p, &l);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::ListenTab(act) = a else { return false };
        match act {
            ListenAction::ToggleEnabled => return self.toggle_enabled(ctx.tx),
            ListenAction::TogglePause => {
                if !self.cfg.enabled || !self.can_capture() {
                    return false;
                }
                self.error = None;
                self.pause = if self.is_paused() { PauseMode::Active } else { PauseMode::Indefinite };
                #[cfg(not(feature = "store"))]
                if let Some(w) = &self.worker {
                    w.set_pause(self.pause);
                }
                self.status = if self.is_paused() { ListenStatus::Paused } else { ListenStatus::Listening };
            }
            ListenAction::PauseUntil8am => {
                if !self.cfg.enabled || !self.can_capture() {
                    return false;
                }
                self.error = None;
                #[cfg(not(feature = "store"))]
                {
                    self.pause = if matches!(self.pause, PauseMode::Until(_)) {
                        PauseMode::Active
                    } else {
                        capture::pause_until_8am_now()
                    };
                    if let Some(w) = &self.worker {
                        w.set_pause(self.pause);
                    }
                }
                self.status = match self.pause {
                    PauseMode::Until(_) => ListenStatus::PausedUntil,
                    PauseMode::Indefinite => ListenStatus::Paused,
                    PauseMode::Active => ListenStatus::Listening,
                };
            }
            ListenAction::OpenPicker(kind) => {
                self.picker = Some(*kind);
                self.picker_scroll = 0.0;
                #[cfg(not(feature = "store"))]
                capture::fetch_devices_async(ctx.tx.clone());
            }
            ListenAction::ClosePicker => {
                self.picker = None;
            }
            ListenAction::SelectDevice(kind, id) => {
                match kind {
                    DeviceKind::Mic => {
                        self.cfg.microphone = id.clone();
                        Self::save("microphone", &toml_string(id));
                    }
                    DeviceKind::Speaker => {
                        self.cfg.speaker = id.clone();
                        Self::save("speaker", &toml_string(id));
                    }
                }
                self.picker = None;
                self.sync_worker(ctx.tx);
            }
            ListenAction::OpenFolder => {
                let dir = transcript::transcripts_dir();
                let _ = std::fs::create_dir_all(&dir);
                unsafe {
                    ShellExecuteW(None, w!("open"), &HSTRING::from(dir.as_os_str()), None, None, SW_SHOWNORMAL);
                }
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::ConfigChanged => {
                let changed = self.cfg != ctx.cfg.listen;
                self.cfg = ctx.cfg.listen.clone();
                self.sync_worker(ctx.tx);
                changed
            }
            AppEvent::Listen(ev) => match ev {
                ListenEvent::Status(st) => {
                    self.status = *st;
                    if matches!(st, ListenStatus::Listening | ListenStatus::SpeechHeard) {
                        self.error = None;
                    }
                    true
                }
                ListenEvent::Devices { mics, speakers } => {
                    self.mics = mics.clone();
                    self.speakers = speakers.clone();
                    self.devices_loaded = true;
                    if self.mics.is_empty() && self.has_key && self.cfg.enabled {
                        self.status = ListenStatus::NoMicrophone;
                    }
                    true
                }
                ListenEvent::TranscriptUpdated(lines) => {
                    self.lines = lines.clone();
                    self.error = None;
                    true
                }
                ListenEvent::AutoResumed => {
                    self.pause = PauseMode::Active;
                    self.status = ListenStatus::Listening;
                    true
                }
                ListenEvent::Error(msg) => {
                    self.error = Some(*msg);
                    true
                }
                ListenEvent::ToggleEnabled => {
                    let toggled = self.toggle_enabled(ctx.tx);
                    // A microphone may have been plugged in since: the next press knows.
                    #[cfg(not(feature = "store"))]
                    if !toggled && self.no_mic() {
                        capture::fetch_devices_async(ctx.tx.clone());
                    }
                    let (glyph, detail) =
                        hotkey_popup(toggled, self.cfg.enabled, self.has_key, self.no_mic());
                    self.popups.push(PopupKind::Note {
                        glyph,
                        title: tr("Listen").into(),
                        detail: tr(detail).into(),
                    });
                    true
                }
            },
            _ => false,
        }
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        let step = delta as f32 / 120.0 * WHEEL_STEP;
        if self.picker.is_some() {
            self.picker_scroll = (self.picker_scroll - step).max(0.0);
        } else {
            self.pin_bottom = false;
            self.scroll = (self.scroll - step).max(0.0);
        }
        true
    }

    fn listen_state(&self) -> Option<(bool, bool, ListenStatus)> {
        #[cfg(not(feature = "store"))]
        let has_worker = self.worker.is_some();
        #[cfg(feature = "store")]
        let has_worker = false;
        Some((self.cfg.enabled && has_worker, self.is_paused(), self.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn hotkey_popup_reports_result_and_blocking_reasons() {
        assert_eq!(hotkey_popup(true, true, true, false), (GLYPH_MIC, "On"));
        assert_eq!(hotkey_popup(true, false, true, false), (GLYPH_MIC_OFF, "Off"));
        // Turning Listen off still reports Off even if key or mic went away.
        assert_eq!(hotkey_popup(true, false, false, false), (GLYPH_MIC_OFF, "Off"));
        assert_eq!(hotkey_popup(true, false, true, true), (GLYPH_MIC_OFF, "Off"));
        // Refused start reports why it cannot start.
        assert_eq!(hotkey_popup(false, false, false, false), (GLYPH_MIC_OFF, "No API key"));
        assert_eq!(hotkey_popup(false, false, true, true), (GLYPH_MIC_OFF, "No microphone"));
        assert_eq!(hotkey_popup(false, false, false, true), (GLYPH_MIC_OFF, "No API key"));
        // Stale key discovered missing during sync_worker.
        assert_eq!(hotkey_popup(true, true, false, false), (GLYPH_MIC_OFF, "No API key"));
    }

    #[test]
    fn layout_keeps_every_control_inside_area_at_usual_and_narrow_widths() {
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
                l.left, l.right, l.state_row, l.toggle_btn, l.pause_btn, l.until_btn,
                l.mic_row, l.spk_row, l.folder_btn, l.right_head, l.right_body,
            ] {
                assert!(inside(r), "rect {r:?} out of {area:?} at w={w}");
            }
            assert!(l.left.x + l.left.w < l.right.x);
            assert!(l.state_row.x + l.state_row.w < l.toggle_btn.x);
            assert!(l.pause_btn.y + l.pause_btn.h < l.until_btn.y);
            assert!(l.until_btn.y + l.until_btn.h < l.mic_row.y);
            assert!(l.mic_row.y + l.mic_row.h < l.spk_row.y);
            assert!(l.spk_row.y + l.spk_row.h < l.folder_btn.y);
        }
    }

    fn sample_panel() -> ListenPanel {
        let mut panel = ListenPanel::bare();
        panel.cfg.enabled = true;
        panel.cfg.microphone = "mic-1".into();
        panel.cfg.speaker = "spk-1".into();
        panel.status = ListenStatus::SpeechHeard;
        panel.mics = vec![
            AudioDevice { id: "mic-1".into(), name: "Studio USB Microphone (Wideband)".into(), default: true },
            AudioDevice { id: "mic-2".into(), name: "Laptop Array Mic".into(), default: false },
        ];
        panel.speakers = vec![
            AudioDevice { id: "spk-1".into(), name: "Wireless Studio Headphones (Stereo)".into(), default: true },
            AudioDevice { id: "spk-2".into(), name: "Monitor Audio Output".into(), default: false },
        ];
        panel.lines = vec![
            TranscriptLine {
                time: "09:42:10".into(),
                speaker: "Me".into(),
                text: "Let's check the release checklist before we wrap up.".into(),
            },
            TranscriptLine {
                time: "09:42:35".into(),
                speaker: "Others".into(),
                text: "Everything on the build pipeline is green, and the updated localization strings for all eleven languages passed review.".into(),
            },
            TranscriptLine {
                time: "09:43:04".into(),
                speaker: "Me".into(),
                text: "Great, I will share the summary right after this call.".into(),
            },
        ];
        panel
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_listen() {
        shot::tab(PanelId::Listen, |p, area, hits| {
            sample_panel().draw(p, area, hits);
        });
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_listen_states() {
        shot::tab_as("tab-listen-nokey", PanelId::Listen, |p, area, hits| {
            let mut panel = ListenPanel::bare();
            panel.has_key = false;
            panel.status = ListenStatus::NoKey;
            panel.mics = vec![AudioDevice { id: "mic-1".into(), name: "Studio USB Microphone".into(), default: true }];
            panel.draw(p, area, hits);
        });
        shot::tab_as("tab-listen-nomic", PanelId::Listen, |p, area, hits| {
            let mut panel = ListenPanel::bare();
            panel.status = ListenStatus::NoMicrophone;
            panel.draw(p, area, hits);
        });
        shot::tab_as("tab-listen-picker", PanelId::Listen, |p, area, hits| {
            let mut panel = sample_panel();
            panel.picker = Some(DeviceKind::Mic);
            panel.draw(p, area, hits);
        });
    }
}
