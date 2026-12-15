//! The preview's window: glass in the middle of the screen, never taking
//! the keyboard.

use std::cell::Cell;
use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
    PostMessageW, RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEWHEEL,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use super::Signal;
use super::content::{Body, Loaded};
use crate::config::{Rgba, SCALE_DEFAULT, Theme, effective_scale};
use crate::events::WM_APP_PREVIEW;
use crate::layout::RectF;
use crate::log;
use crate::monitors::{self, MonitorInfo};
use crate::render::device::RenderDevice;
use crate::render::image::upload_pbgra;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

thread_local! {
    static UI_SCALE: Cell<u16> = const { Cell::new(SCALE_DEFAULT) };
}

const CLASS: PCWSTR = w!("PixelPerchPreview");

/// Sizes in DIP.
const RADIUS: f32 = 18.0;
const HEAD: f32 = 52.0;
const PAD: f32 = 12.0;
const BUTTON: f32 = 36.0;
/// A picture never gets more of the screen than this, nor less room than that.
const SHARE: f32 = 0.78;
const LEAST: (f32, f32) = (400.0, 180.0);
const TEXT_PAGE: (f32, f32) = (780.0, 620.0);
const ICON_PAGE: (f32, f32) = (400.0, 190.0);
const ICON: f32 = 128.0;
const LINE_H: f32 = 18.0;
const TEXT: f32 = 13.0;
/// How far one notch of the wheel goes.
const WHEEL_LINES: i32 = 3;
const DENSE: u8 = 0xF6;
const TAB: &str = "    ";

const GLYPH_OPEN: char = '\u{E8A7}';
const GLYPH_CLOSE: char = '\u{E711}';

/// The body's size (DIP) for a file on a screen of `screen` DIP.
fn body_size(body: &Body, screen: (f32, f32), scale: f32) -> (f32, f32) {
    let most = (screen.0 * SHARE, screen.1 * SHARE - HEAD);
    match body {
        Body::Picture(p) => {
            let own = (p.size.0.max(1) as f32 / scale, p.size.1.max(1) as f32 / scale);
            let k = (most.0 / own.0).min(most.1 / own.1).min(1.0);
            ((own.0 * k).round(), (own.1 * k).round())
        }
        Body::Text(_) => (TEXT_PAGE.0.min(most.0), TEXT_PAGE.1.min(most.1)),
        Body::Icon(_) => ICON_PAGE,
    }
}

/// `text` in lines of at most `cols` characters.
fn lines(text: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(8);
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.replace('\t', TAB);
        let chars: Vec<char> = line.chars().filter(|c| !c.is_control()).collect();
        if chars.is_empty() {
            out.push(String::new());
        }
        out.extend(chars.chunks(cols).map(|c| c.iter().collect::<String>()));
    }
    out
}

/// The theme with a thicker tint: what is behind must not show through the
/// words of a text.
fn dense(theme: &Theme) -> Theme {
    let t = theme.tint;
    Theme { tint: Rgba(t.0, t.1, t.2, t.3.max(DENSE)), ..theme.clone() }
}

/// The header's buttons for a window `w` DIP wide: open, close.
fn buttons(w: f32) -> [RectF; 2] {
    let y = (HEAD - BUTTON) / 2.0;
    let close = RectF { x: w - PAD - BUTTON + 4.0, y, w: BUTTON, h: BUTTON };
    [RectF { x: close.x - BUTTON, ..close }, close]
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Clicks and the wheel go to the island's window, which owns everything.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let say = |s: Signal, l: isize| {
            let island = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut _);
            let _ = PostMessageW(Some(island), WM_APP_PREVIEW, WPARAM(s as usize), LPARAM(l));
        };
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONUP => {
                let mut r = Default::default();
                let _ = GetClientRect(hwnd, &mut r);
                let dpi_scale = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let scale = effective_scale(dpi_scale, UI_SCALE.get());
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32 / scale, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / scale);
                let [open, close] = buttons(r.right as f32 / scale);
                if close.contains(x, y) {
                    say(Signal::Close, 0);
                } else if open.contains(x, y) {
                    say(Signal::Open, 0);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                say(Signal::Wheel, ((wp.0 >> 16) & 0xFFFF) as i16 as isize);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub struct PreviewWindow {
    hwnd: HWND,
    visual: IslandVisual,
    file: Loaded,
    picture: Option<ID2D1Bitmap1>,
    lines: Vec<String>,
    /// The first line on view.
    top: usize,
    size: (f32, f32),
    scale: f32,
}

impl PreviewWindow {
    pub fn open(file: Loaded, explorer: HWND, island: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme, ui_scale: u16) -> Result<PreviewWindow> {
        register_class();
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd =
            unsafe { CreateWindowExW(ex, CLASS, w!("PixelPerch preview"), WS_POPUP, 0, 0, 16, 16, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let on = BOOL(1);
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, island.0 as isize);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
        }
        let visual = IslandVisual::new(dev, hwnd).inspect_err(|_| unsafe {
            let _ = DestroyWindow(hwnd);
        })?;
        // From here on dropping it destroys the window.
        let mut w = PreviewWindow { hwnd, visual, file, picture: None, lines: Vec::new(), top: 0, size: LEAST, scale: 1.0 };
        w.visual.set_theme(&dense(theme))?;
        w.refresh(explorer, dev, text, theme, ui_scale)?;
        let middle = Vector2 { x: w.size.0 * w.scale / 2.0, y: w.size.1 * w.scale / 2.0 };
        w.visual.pop(middle, true)?;
        Ok(w)
    }

    pub fn file(&self) -> &Loaded {
        &self.file
    }

    /// Shows another file in the same window.
    pub fn show(&mut self, file: Loaded, explorer: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme, ui_scale: u16) -> Result<()> {
        self.file = file;
        self.refresh(explorer, dev, text, theme, ui_scale)
    }

    fn refresh(&mut self, explorer: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme, ui_scale: u16) -> Result<()> {
        UI_SCALE.set(ui_scale);
        let mon: MonitorInfo = monitors::info_for(unsafe { MonitorFromWindow(explorer, MONITOR_DEFAULTTONEAREST) }).ok_or_else(windows::core::Error::empty)?;
        let s = effective_scale(mon.scale, ui_scale);
        self.scale = s;
        let (bw, bh) = body_size(&self.file.body, (mon.rect.width() as f32 / s, mon.rect.height() as f32 / s), s);
        self.size = (bw.max(LEAST.0) + 2.0 * PAD, bh.max(LEAST.1) + HEAD + PAD);
        self.picture = match &self.file.body {
            Body::Picture(p) | Body::Icon(Some(p)) => Some(upload_pbgra(dev, p.size.0, p.size.1, &p.data)?),
            Body::Text(_) | Body::Icon(None) => None,
        };
        self.top = 0;
        self.lines = Vec::new();
        let (w, h) = ((self.size.0 * s).round(), (self.size.1 * s).round());
        self.visual.resize_content(dev, w, h)?;
        self.visual.set_shape(Vector2 { x: w, y: h }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false)?;
        self.draw(dev, text, theme)?;
        let (x, y) = (mon.rect.left + (mon.rect.width() - w as i32) / 2, mon.rect.top + (mon.rect.height() - h as i32) / 2);
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w as i32, h as i32, SWP_NOACTIVATE | SWP_SHOWWINDOW) }
    }

    fn body_rect(&self) -> RectF {
        RectF { x: PAD, y: HEAD, w: self.size.0 - 2.0 * PAD, h: self.size.1 - HEAD - PAD }
    }

    /// Lines of text that fit.
    fn page(&self) -> usize {
        ((self.body_rect().h - 2.0 * PAD) / LINE_H).floor().max(1.0) as usize
    }

    pub fn scroll(&mut self, delta: i32, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let by = -(delta.signum() * WHEEL_LINES * (delta.abs() / 120).max(1));
        let last = self.lines.len().saturating_sub(self.page());
        let top = self.top.saturating_add_signed(by as isize).min(last);
        if top == self.top {
            return;
        }
        self.top = top;
        if let Err(e) = self.draw(dev, text, theme) {
            log::debug(&format!("preview redraw failed: {e}"));
        }
    }

    fn draw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        let body = self.body_rect();
        let mono = TextStyle { size: TEXT, color: theme.text, mono: true, ..TextStyle::default() };
        let (page, top) = (self.page(), self.top);
        let PreviewWindow { visual, file, picture, lines: shown, size, scale, .. } = self;
        draw_on(visual.content_surface(), &dev.dwrite, text, theme, *scale, |p| {
            draw_head(p, size.0, file, theme);
            match (&file.body, &*picture) {
                (Body::Picture(px), Some(bmp)) => p.image(bmp, fitted(px.size, body, *scale), 10.0),
                (Body::Icon(_), Some(bmp)) => p.scaled_image(bmp, RectF { x: body.x + (body.w - ICON) / 2.0, y: body.y + (body.h - ICON) / 2.0, w: ICON, h: ICON }),
                (Body::Text(t), _) => {
                    p.round_rect(body, 10.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x0E));
                    let inner = body.inset(PAD);
                    if shown.is_empty() {
                        let one = p.text_width("0000000000", &mono) / 10.0;
                        *shown = lines(t, (inner.w / one.max(1.0)).floor() as usize);
                    }
                    for (k, l) in shown.iter().skip(top).take(page).enumerate() {
                        p.text(l, RectF { y: inner.y + k as f32 * LINE_H, h: LINE_H, ..inner }, &mono);
                    }
                }
                _ => {}
            }
        })
    }
}

/// A picture in the middle of `r`, no larger than it is.
fn fitted(px: (u32, u32), r: RectF, scale: f32) -> RectF {
    let own = (px.0.max(1) as f32 / scale, px.1.max(1) as f32 / scale);
    let k = (r.w / own.0).min(r.h / own.1).min(1.0);
    let (w, h) = (own.0 * k, own.1 * k);
    RectF { x: r.x + (r.w - w) / 2.0, y: r.y + (r.h - h) / 2.0, w, h }
}

fn draw_head(p: &mut Painter, w: f32, file: &Loaded, theme: &Theme) {
    let [open, close] = buttons(w);
    let x = PAD + 6.0;
    let room = open.x - x - 8.0;
    p.text(&file.name, RectF { x, y: 8.0, w: room, h: 20.0 }, &TextStyle { size: 14.0, weight: 600, color: theme.text, ..TextStyle::default() });
    p.text(&file.facts, RectF { x, y: 27.0, w: room, h: 16.0 }, &TextStyle { size: 11.5, color: theme.subtext, align: Align::Left, ..TextStyle::default() });
    p.icon(GLYPH_OPEN, open, 14.0, theme.text);
    p.icon(GLYPH_CLOSE, close, 13.0, theme.text);
}

impl Drop for PreviewWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::content::Pixels;
    use super::*;

    const SCREEN: (f32, f32) = (1536.0, 864.0);

    fn picture(w: u32, h: u32) -> Body {
        Body::Picture(Pixels { size: (w, h), data: Vec::new() })
    }

    #[test]
    fn pictures_keep_their_shape_and_fit_the_screen() {
        let (w, h) = body_size(&picture(4000, 3000), SCREEN, 1.25);
        assert!(w <= SCREEN.0 * SHARE && h + HEAD <= SCREEN.1 * SHARE + 1.0);
        assert!((w / h - 4.0 / 3.0).abs() < 0.01);
        // A small one isn't blown up.
        assert_eq!(body_size(&picture(125, 50), SCREEN, 1.25), (100.0, 40.0));
    }

    #[test]
    fn a_small_picture_sits_in_the_middle() {
        let r = fitted((125, 50), RectF { x: 0.0, y: 0.0, w: 300.0, h: 140.0 }, 1.25);
        assert_eq!(r, RectF { x: 100.0, y: 50.0, w: 100.0, h: 40.0 });
    }

    #[test]
    fn long_lines_go_on_below_and_empty_ones_stay() {
        assert_eq!(lines("0123456789ab\n\nx\ty", 10), ["0123456789", "ab", "", "x    y"]);
    }

    #[test]
    fn the_buttons_are_inside_the_header() {
        let [open, close] = buttons(424.0);
        assert!(open.x + open.w <= close.x && close.x + close.w <= 424.0);
        assert!(open.y >= 0.0 && open.y + open.h <= HEAD);
    }
}
